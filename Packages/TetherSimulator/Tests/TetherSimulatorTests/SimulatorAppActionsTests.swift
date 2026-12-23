import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

private let udid = "E3278E70-BBC7-4357-84E8-0609BDBB7975"

/// Output of `xcrun simctl status_bar <udid> list` as captured on an iOS 26.3 simulator
/// (Xcode 27.2), after the override named in each constant's comment.
private enum RealListing {
    /// Nothing overridden.
    static let nothing = """
        Current Status Bar Overrides:
        =============================

        """

    /// `override --time 9:41 --dataNetwork wifi --wifiMode active --wifiBars 3 --cellularMode active
    /// --cellularBars 4 --operatorName '' --batteryState charged --batteryLevel 100`
    static let clean = """
        Current Status Bar Overrides:
        =============================
        Time: 9:41
        DataNetworkType: 11
        WiFi Mode: 3, WiFi Bars: 3
        Cell Mode: 3, Cell Bars: 4
        Operator Name:
        Battery State: 2, Battery Level: 100, Not Charging: 0

        """

    /// `override --time 9:41 --dataNetwork wifi --wifiMode active --wifiBars 3 --cellularMode notSupported
    /// --cellularBars 0 --operatorName '' --batteryState discharging --batteryLevel 20`
    static let wifiOnly = """
        Current Status Bar Overrides:
        =============================
        Time: 9:41
        DataNetworkType: 11
        WiFi Mode: 3, WiFi Bars: 3
        Cell Mode: 0, Cell Bars: 0
        Operator Name:
        Battery State: 0, Battery Level: 20, Not Charging: 0

        """

    /// `override --batteryLevel 5`
    static let batteryLevelOnly = """
        Current Status Bar Overrides:
        =============================
        Battery State: 2, Battery Level: 5, Not Charging: 0

        """

    /// `override --time 9:41 --batteryLevel 50`
    static let timeAndBattery = """
        Current Status Bar Overrides:
        =============================
        Time: 9:41
        Battery State: 2, Battery Level: 50, Not Charging: 0

        """

    /// `override --dataNetwork lte`
    static let lteOnly = """
        Current Status Bar Overrides:
        =============================
        DataNetworkType: 8
        WiFi Mode: 0, WiFi Bars: 0
        Cell Mode: 3, Cell Bars: 4
        Operator Name: Carrier

        """

    /// `override --dataNetwork hide`
    static let hideOnly = """
        Current Status Bar Overrides:
        =============================
        DataNetworkType: 0
        WiFi Mode: 0, WiFi Bars: 0
        Cell Mode: 3, Cell Bars: 4
        Operator Name: Carrier

        """

    /// `override --dataNetwork wifi`
    static let wifiDataOnly = """
        Current Status Bar Overrides:
        =============================
        DataNetworkType: 1
        WiFi Mode: 3, WiFi Bars: 3

        """

    /// `override --time 10:30 --dataNetwork lte-a`, as a later Xcode might print it, with a line
    /// this code has never seen.
    static let unknownLine = """
        Current Status Bar Overrides:
        =============================
        Time: 10:30
        Signal Strength: strong

        """
}

struct StatusBarListingTests {
    @Test func nothingOverriddenIsEmpty() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.nothing))
        #expect(listing.isEmpty)
    }

    @Test func parsesEveryLineOfTheCleanOverride() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.clean))
        #expect(!listing.isEmpty)
        #expect(listing.time == "9:41")
        #expect(listing.dataNetworkCode == 11)
        #expect(listing.wifi?.mode == 3 && listing.wifi?.bars == 3)
        #expect(listing.cell?.mode == 3 && listing.cell?.bars == 4)
        #expect(listing.operatorName == "")
        #expect(listing.battery?.state == 2 && listing.battery?.level == 100)
    }

    /// The reading the Apple-style override needs, from the real output alone.
    @Test func theCleanOverrideReadsBackAsClean() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.clean))
        #expect(listing.override == StatusBarOverride.clean)
    }

    @Test func codeElevenWithoutAWifiSignalIsFiveG() throws {
        let listing = try #require(StatusBarListing(parsing: "Current Status Bar Overrides:\n====\nDataNetworkType: 11\nCell Mode: 3, Cell Bars: 1\nOperator Name: Carrier\n"))
        #expect(listing.override.dataNetwork == .fiveG)
    }

    @Test func aWifiOnlyBarReadsBack() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.wifiOnly))
        var expected = StatusBarOverride.clean
        expected.cellularMode = .notSupported
        expected.cellularBars = 0
        expected.batteryState = .discharging
        expected.batteryLevel = 20
        #expect(listing.override == expected)
    }

    @Test func aCellularDataNetworkListsWifiAsZeros() throws {
        let lte = try #require(StatusBarListing(parsing: RealListing.lteOnly)).override
        #expect(lte.dataNetwork == .lte)
        #expect(lte.wifiMode == nil && lte.wifiBars == nil)
        #expect(lte.cellularMode == .active && lte.cellularBars == 4)
        let hide = try #require(StatusBarListing(parsing: RealListing.hideOnly)).override
        #expect(hide.dataNetwork == StatusBarOverride.DataNetwork.hide)
        let wifi = try #require(StatusBarListing(parsing: RealListing.wifiDataOnly)).override
        #expect(wifi.dataNetwork == .wifi && wifi.wifiMode == .active && wifi.wifiBars == 3)
        #expect(wifi.cellularMode == nil)
    }

    @Test func everyDataNetworkCodeThatSimctlPrintsMapsBack() {
        // Observed one by one with `override --dataNetwork <name>` on iOS 26.3.
        let observed: [(Int, StatusBarOverride.DataNetwork)] = [
            (0, .hide), (1, .wifi), (6, .threeG), (7, .fourG), (8, .lte), (9, .lteAdvanced), (10, .ltePlus),
            (11, .fiveG), (12, .fiveGPlus), (13, .fiveGUWB), (14, .fiveGUC),
        ]
        for (code, network) in observed {
            #expect(StatusBarOverride.DataNetwork(listedCode: code) == network, "code \(code)")
        }
        #expect(StatusBarOverride.DataNetwork(listedCode: 99) == nil)
        #expect(Set(observed.map(\.1)) == Set(StatusBarOverride.DataNetwork.allCases))
    }

    @Test func modeNumbersMapToTheModesThatCanBeSet() {
        #expect(StatusBarOverride.WiFiMode(listedValue: 1) == .searching)
        #expect(StatusBarOverride.WiFiMode(listedValue: 2) == .failed)
        #expect(StatusBarOverride.WiFiMode(listedValue: 3) == .active)
        #expect(StatusBarOverride.WiFiMode(listedValue: 0) == nil)
        #expect(StatusBarOverride.CellularMode(listedValue: 0) == .notSupported)
        #expect(StatusBarOverride.CellularMode(listedValue: 3) == .active)
        #expect(StatusBarOverride.BatteryState(listedValue: 0) == .discharging)
        #expect(StatusBarOverride.BatteryState(listedValue: 1) == .charging)
        #expect(StatusBarOverride.BatteryState(listedValue: 2) == .charged)
        #expect(StatusBarOverride.BatteryState(listedValue: 9) == nil)
    }

    @Test func aTimeIsNotInvented() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.batteryLevelOnly))
        #expect(listing.override.time == nil)
        #expect(listing.override.batteryLevel == 5)
    }

    @Test func outputWithoutTheHeadingOrWithAnUnknownLineCannotBeParsed() {
        #expect(StatusBarListing(parsing: "") == nil)
        #expect(StatusBarListing(parsing: "Unknown command '(null)'") == nil)
        #expect(StatusBarListing(parsing: RealListing.unknownLine) == nil)
        #expect(StatusBarListing(parsing: "Current Status Bar Overrides:\n====\nDataNetworkType: lots\n") == nil)
        #expect(StatusBarListing(parsing: "Current Status Bar Overrides:\n====\nWiFi Mode: 3\n") == nil)
    }

    // MARK: Filling in from what this session set

    @Test func theRememberedOverrideIsUsedWhenTheListingAgreesWithIt() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.timeAndBattery))
        let remembered = StatusBarOverride(time: "9:41", batteryLevel: 50)
        // The listing alone would say the battery is "charged" too, which was never set.
        #expect(listing.override.batteryState == .charged)
        #expect(StatusBarListing.reading(listing, remembered: remembered) == remembered)
    }

    @Test func theCleanOverrideKeepsItsDataNetworkAndCarrierName() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.clean))
        #expect(StatusBarListing.reading(listing, remembered: .clean) == .clean)
    }

    @Test func theListingWinsWhenItDisagreesWithWhatWasSet() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.timeAndBattery))
        // Someone changed the level since.
        let stale = StatusBarOverride(time: "9:41", batteryLevel: 80)
        #expect(StatusBarListing.reading(listing, remembered: stale) == listing.override)
        // Someone added a time we never set.
        let noTime = StatusBarOverride(batteryLevel: 50)
        #expect(StatusBarListing.reading(listing, remembered: noTime) == listing.override)
        // Someone added a battery value we never set.
        let timeOnly = StatusBarOverride(time: "9:41")
        #expect(StatusBarListing.reading(listing, remembered: timeOnly) == listing.override)
    }

    @Test func withNothingRememberedTheListingIsTheAnswer() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.timeAndBattery))
        #expect(StatusBarListing.reading(listing, remembered: nil) == listing.override)
        #expect(StatusBarListing.reading(listing, remembered: StatusBarOverride()) == listing.override)
    }

    @Test func rememberedValuesAreClampedBeforeTheyAreCompared() throws {
        let listing = try #require(StatusBarListing(parsing: RealListing.batteryLevelOnly))
        let remembered = StatusBarOverride(batteryLevel: 5)
        #expect(StatusBarListing.reading(listing, remembered: remembered) == remembered)
    }
}

struct SimulatorStatusBarMemoryTests {
    @Test func remembersUntilTheNextBootAndForgetsOnAnEmptyOverride() {
        let memory = SimulatorStatusBarMemory()
        let clean = StatusBarOverride.clean
        #expect(memory.override(for: udid, bootTime: "boot-1") == nil)
        memory.set(clean, for: udid, bootTime: "boot-1")
        #expect(memory.override(for: udid, bootTime: "boot-1") == clean)
        #expect(memory.override(for: udid, bootTime: "boot-2") == nil)
        #expect(memory.override(for: "another", bootTime: "boot-1") == nil)
        memory.set(StatusBarOverride(), for: udid, bootTime: "boot-1")
        #expect(memory.override(for: udid, bootTime: "boot-1") == nil)
        memory.set(clean, for: udid, bootTime: nil)
        #expect(memory.override(for: udid, bootTime: nil) == clean)
        memory.set(nil, for: udid, bootTime: nil)
        #expect(memory.override(for: udid, bootTime: nil) == nil)
    }
}

struct SimulatorAppActionsTests {
    // MARK: Kinds

    @Test func iPhonesAndIPadsDoAllTheActions() {
        #expect(SimulatorAppActions.kinds(for: .iOS) == .all)
        #expect(SimulatorAppActions.kinds(for: .iPadOS) == .all)
    }

    @Test func otherPlatformsClaimNothingThatWasNotSeenWorking() {
        for platform in [DevicePlatform.watchOS, .tvOS, .visionOS, .android] {
            #expect(SimulatorAppActions.kinds(for: platform).isEmpty, "\(platform)")
        }
    }

    // MARK: Push notifications

    @Test func aValidPayloadAndABundleIDPass() throws {
        let target = try SimulatorAppActions.validatedPushTarget(payload: Data(PushPayload.example.utf8), bundleID: "  dev.tether.fixture\n")
        #expect(target == "dev.tether.fixture")
    }

    @Test func payloadProblemsAreThrownAsTheyAre() {
        func problem(_ payload: String) -> PushPayloadProblem? {
            do {
                _ = try SimulatorAppActions.validatedPushTarget(payload: Data(payload.utf8), bundleID: "dev.tether.fixture")
                return nil
            } catch {
                return error as? PushPayloadProblem
            }
        }
        #expect(problem("{\"aps\":") != nil)
        if case .notJSON = problem("{\"aps\":") {} else { Issue.record("not JSON was not reported") }
        #expect(problem("[1, 2]") == .notAnObject)
        #expect(problem("{\"alert\": \"x\"}") == .missingAPS)
        let large = "{\"aps\": {\"alert\": \"\(String(repeating: "x", count: 5000))\"}}"
        #expect(problem(large) == .tooLarge(bytes: large.utf8.count))
        #expect(problem(PushPayload.example) == nil)
    }

    @Test func aPayloadProblemComesBeforeABlankBundleID() {
        #expect(throws: PushPayloadProblem.self) {
            try SimulatorAppActions.validatedPushTarget(payload: Data("nope".utf8), bundleID: "")
        }
    }

    @Test func aBlankBundleIDIsRefusedInOneSentence() {
        for blank in ["", "   ", "\n"] {
            #expect(throws: DeviceError.operationFailed("Say which app gets the notification, by its bundle identifier.")) {
                try SimulatorAppActions.validatedPushTarget(payload: Data(PushPayload.example.utf8), bundleID: blank)
            }
        }
    }

    @Test func pushArgumentsNameTheDeviceAppAndFile() {
        let file = URL(filePath: "/tmp/tether-push-1.json")
        #expect(SimulatorAppActions.pushArguments(udid: udid, bundleID: "com.example.app", payloadFile: file) == ["push", udid, "com.example.app", "/tmp/tether-push-1.json"])
    }

    // MARK: Permissions

    @Test func everySimctlServiceHasItsExpectedName() throws {
        let helpNames: Set = [
            "all", "calendar", "contacts-limited", "contacts", "location", "location-always", "photos-add", "photos",
            "media-library", "microphone", "motion", "reminders", "siri",
        ]
        let storeNames: Set = [
            "camera", "notifications", "notifications-critical", "photos-limited", "speech", "face-id", "user-tracking", "home-kit",
        ]
        #expect(Set(PrivacyService.allCases.map(\.rawValue)) == helpNames.union(storeNames))
        for change in PermissionChange.allCases {
            for service in PrivacyService.allCases where helpNames.contains(service.rawValue) {
                let arguments = try SimulatorAppActions.privacyArguments(udid: udid, change: change, service: service, bundleID: "com.example.app", deviceName: "iPhone")
                #expect(arguments == ["privacy", udid, change.rawValue, service.rawValue, "com.example.app"])
            }
        }
        #expect(PermissionChange.allCases.map(\.rawValue) == ["grant", "revoke", "reset"])
    }

    @Test func resetWithoutAnAppResetsEveryApp() throws {
        #expect(try SimulatorAppActions.privacyArguments(udid: udid, change: .reset, service: .all, bundleID: nil, deviceName: "iPhone") == ["privacy", udid, "reset", "all"])
        #expect(try SimulatorAppActions.privacyArguments(udid: udid, change: .reset, service: .photos, bundleID: " ", deviceName: "iPhone") == ["privacy", udid, "reset", "photos"])
    }

    @Test func grantAndRevokeNeedAnAppAndSayWhat() {
        for change in [PermissionChange.grant, .revoke] {
            for missing in [nil, "", "  "] as [String?] {
                do {
                    _ = try SimulatorAppActions.privacyArguments(udid: udid, change: change, service: .location, bundleID: missing, deviceName: "iPhone 17")
                    Issue.record("\(change) without an app was accepted")
                } catch let error as DeviceError {
                    #expect(
                        error == .operationFailed("To \(change.rawValue) access to location, say which app by its bundle identifier. Only reset works for every app on iPhone 17 at once."))
                } catch {
                    Issue.record("unexpected error \(error)")
                }
            }
        }
    }

    @Test func theBundleIDIsTrimmed() throws {
        let arguments = try SimulatorAppActions.privacyArguments(udid: udid, change: .grant, service: .microphone, bundleID: "  com.example.app ", deviceName: "iPhone")
        #expect(arguments.last == "com.example.app")
    }

    // MARK: Status bar

    @Test func nilAndEmptyOverridesOnlyClear() {
        #expect(SimulatorAppActions.overrideFlags(for: nil) == nil)
        #expect(SimulatorAppActions.overrideFlags(for: StatusBarOverride()) == nil)
        // A time of white space is dropped by `clamped()`, which leaves nothing to set.
        #expect(SimulatorAppActions.overrideFlags(for: StatusBarOverride(time: "  ")) == nil)
    }

    @Test func theCleanOverrideIsOneFlagPerField() {
        #expect(
            SimulatorAppActions.overrideFlags(for: .clean) == [
                "--time", "9:41", "--dataNetwork", "wifi", "--wifiMode", "active", "--wifiBars", "3",
                "--cellularMode", "active", "--cellularBars", "4", "--operatorName", "", "--batteryState", "charged", "--batteryLevel", "100",
            ])
    }

    @Test func anEmptyCarrierNameIsAnEmptyArgumentNotAMissingOne() throws {
        let flags = try #require(SimulatorAppActions.overrideFlags(for: StatusBarOverride(operatorName: "")))
        #expect(flags == ["--operatorName", ""])
    }

    @Test func onlyTheFieldsThatAreSetBecomeFlags() {
        #expect(SimulatorAppActions.overrideFlags(for: StatusBarOverride(batteryState: .charging)) == ["--batteryState", "charging"])
        #expect(
            SimulatorAppActions.overrideFlags(for: StatusBarOverride(dataNetwork: .fiveGUWB, cellularMode: .notSupported, operatorName: "Tether Mobile"))
                == ["--dataNetwork", "5g-uwb", "--cellularMode", "notSupported", "--operatorName", "Tether Mobile"])
    }

    @Test func valuesAreClampedIntoTheirRanges() {
        let flags = SimulatorAppActions.overrideFlags(for: StatusBarOverride(wifiBars: 9, cellularBars: -2, batteryLevel: 250))
        #expect(flags == ["--wifiBars", "3", "--cellularBars", "0", "--batteryLevel", "100"])
    }

    @Test func everyDataNetworkAndModeUsesTheNameSimctlAccepts() {
        // Straight from `simctl status_bar` help.
        #expect(Set(StatusBarOverride.DataNetwork.allCases.map(\.rawValue)) == ["hide", "wifi", "3g", "4g", "lte", "lte-a", "lte+", "5g", "5g+", "5g-uwb", "5g-uc"])
        #expect(Set(StatusBarOverride.WiFiMode.allCases.map(\.rawValue)) == ["searching", "failed", "active"])
        #expect(Set(StatusBarOverride.CellularMode.allCases.map(\.rawValue)) == ["notSupported", "searching", "failed", "active"])
        #expect(Set(StatusBarOverride.BatteryState.allCases.map(\.rawValue)) == ["charging", "charged", "discharging"])
    }

    @Test func aRefusedTimeGetsAHintAndAnotherFailureDoesNot() {
        let refused = "Simulator device failed to complete the requested operation. Invalid argument. Invalid, non-ISO date/time string."
        let message = SimulatorAppActions.statusBarFailure(summary: refused, override: StatusBarOverride(time: "10:00"), deviceName: "iPhone 17")
        #expect(message.hasPrefix("Could not change the status bar of iPhone 17: \(refused)"))
        #expect(message.contains("The time \"10:00\" was not accepted."))
        let other = SimulatorAppActions.statusBarFailure(summary: "Operation not permitted.", override: StatusBarOverride(batteryLevel: 5), deviceName: "iPhone 17")
        #expect(other == "Could not change the status bar of iPhone 17: Operation not permitted.")
    }

    @Test func aPlainTimeBecomesTodaysDateWithFractionalSecondsAndTheOffset() throws {
        let hanoi = try #require(TimeZone(identifier: "Asia/Ho_Chi_Minh"))
        let losAngeles = try #require(TimeZone(identifier: "America/Los_Angeles"))
        let kolkata = try #require(TimeZone(identifier: "Asia/Kolkata"))
        // 2026-12-04 03:00 UTC: the 4th in Hanoi and Kolkata, still the 3rd in Los Angeles.
        let now = Date(timeIntervalSince1970: 1_796_353_200)
        #expect(SimulatorAppActions.datedTime("10:00", now: now, timeZone: hanoi) == "2026-12-04T10:00:00.000+07:00")
        #expect(SimulatorAppActions.datedTime("9:05", now: now, timeZone: losAngeles) == "2026-12-03T09:05:00.000-08:00")
        #expect(SimulatorAppActions.datedTime("22:00", now: now, timeZone: kolkata) == "2026-12-04T22:00:00.000+05:30")
        for notATime in ["", "10", "10:0", "24:00", "10:60", "10:00:00", "ten:00", "2007-01-09T09:41:00.000-08:00", "-1:00", "١٠:٠٠"] {
            #expect(SimulatorAppActions.datedTime(notATime, now: now, timeZone: hanoi) == nil, Comment(rawValue: notATime))
        }
    }

    @Test func onlyARefusedPlainTimeIsTriedAgainAsADate() throws {
        let hanoi = try #require(TimeZone(identifier: "Asia/Ho_Chi_Minh"))
        let now = Date(timeIntervalSince1970: 1_796_353_200)
        let refused = "Invalid argument. Invalid, non-ISO date/time string."
        let override = StatusBarOverride(time: " 10:00 ", batteryLevel: 80)
        let retry = try #require(SimulatorAppActions.datedRetry(of: override, refusedWith: refused, now: now, timeZone: hanoi))
        #expect(retry.time == "2026-12-04T10:00:00.000+07:00")
        #expect(retry.batteryLevel == 80)
        // Another refusal, a time that is already a date, and no time at all are not retried.
        #expect(SimulatorAppActions.datedRetry(of: override, refusedWith: "Operation not permitted.", now: now, timeZone: hanoi) == nil)
        let dated = StatusBarOverride(time: "2007-01-09T09:41:00-08:00")
        #expect(SimulatorAppActions.datedRetry(of: dated, refusedWith: refused, now: now, timeZone: hanoi) == nil)
        #expect(SimulatorAppActions.datedRetry(of: StatusBarOverride(batteryLevel: 5), refusedWith: refused, now: now, timeZone: hanoi) == nil)
    }

    // MARK: What simctl says

    private func output(_ status: Int32 = 0, out: String = "", error: String = "") -> ProcessOutput {
        ProcessOutput(status: status, standardOutput: out, standardError: error)
    }

    @Test func aQuietSuccessIsNoProblem() {
        #expect(SimulatorAppActions.problem(in: output(out: "Notification sent to 'dev.tether.fixture'\n")) == nil)
        #expect(SimulatorAppActions.problem(in: output()) == nil)
    }

    @Test func aFailureIsSummarisedWithoutTheDomainAndCodeHeader() throws {
        // Real: `simctl push` with a file that is not there.
        let real = """
            An error was encountered processing the command (domain=NSCocoaErrorDomain, code=260):
            The file “nonexistent.json” couldn’t be opened because there is no such file.
            The file doesn’t exist.
            Underlying error (domain=NSPOSIXErrorDomain, code=2):
            \tThe operation couldn’t be completed. No such file or directory
            \tNo such file or directory

            """
        let problem = try #require(SimulatorAppActions.problem(in: output(4, error: real)))
        #expect(!problem.contains("domain="))
        #expect(problem.hasPrefix("The file “nonexistent.json” couldn’t be opened because there is no such file."))
    }

    @Test func anErrorPrintedWithExitStatusZeroStillCounts() throws {
        // Real: `simctl push` with a payload file that is not JSON exits with 0.
        let real = """
            An error was encountered processing the command (domain=NSCocoaErrorDomain, code=3840):
            The data couldn’t be read because it isn’t in the correct format.
            The data is not in the correct format.

            """
        let problem = try #require(SimulatorAppActions.problem(in: output(0, error: real)))
        #expect(problem == "The data couldn’t be read because it isn’t in the correct format. The data is not in the correct format.")
    }

    @Test func eachLineIsSaidOnceAndEndsWithAFullStop() {
        // Real: `status_bar override --time 10:00`.
        let real = """
            An error was encountered processing the command (domain=NSPOSIXErrorDomain, code=22):
            Simulator device failed to complete the requested operation.
            Invalid argument
            Underlying error (domain=NSPOSIXErrorDomain, code=22):
            \tInvalid, non-ISO date/time string
            \tInvalid argument

            """
        #expect(
            SimulatorAppActions.summary(of: real)
                == "Simulator device failed to complete the requested operation. Invalid argument. Invalid, non-ISO date/time string.")
    }

    @Test func aNotificationNobodyAllowedIsToldApart() {
        // Real: `push` to an app that was never allowed to show notifications.
        let real = """
            An error was encountered processing the command (domain=UNErrorDomain, code=2003):
            Simulator device failed to complete the requested operation.
            Underlying error (domain=UNErrorDomain, code=2003):
            \tRepository could not save notification. Source is not authorized.

            """
        #expect(SimulatorAppActions.needsNotificationPermission(output(211, error: real)))
        #expect(!SimulatorAppActions.needsNotificationPermission(output(211, error: "Invalid device state")))
    }

    @Test func aFailureWithNoTextSaysSo() {
        #expect(SimulatorAppActions.problem(in: output(3)) == "simctl reported an error.")
    }
}
