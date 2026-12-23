import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

/// Run with the built agent and a fresh emulator, before any app has asked for GPS.
/// TETHER_ANDROID_LOCATION_TEST=1 Scripts/with-emulator.sh TetherTest-Location \
///     Scripts/heavy.sh swift test -j 8 --package-path Packages/TetherAndroid --filter AndroidLocationLiveTests
@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_ANDROID_LOCATION_TEST"] == "1"))
struct AndroidLocationLiveTests {
    @Test func aHolderCanTurnLocationOffWithoutBlockingTheNextHold() async throws {
        let environment = ProcessInfo.processInfo.environment
        let name = try #require(environment["TETHER_EMULATOR_AVD"])
        let pid = try #require(environment["TETHER_EMULATOR_PID"].flatMap(Int32.init))
        let port = try #require(environment["TETHER_EMULATOR_CONSOLE_PORT"].flatMap(Int.init))
        try #require(name.hasPrefix("TetherTest-"))
        let deadline = ContinuousClock.now + .seconds(180)
        while true {
            let matches = AndroidSDK.runningEmulators(requireAnnouncements: true).filter { $0.avdName == name }
            if let emulator = matches.first {
                try #require(matches.count == 1 && emulator.processID == pid && emulator.consolePort == port)
                if await AndroidBackend.hasFinishedBooting(emulator) { break }
            }
            guard ContinuousClock.now < deadline else { throw DeviceError.timedOut("the test emulator to boot") }
            try await Task.sleep(for: .milliseconds(500))
        }
        let session = try await AndroidBackend().openAndroidSession(for: DeviceID(name))
        defer { Task { await session.invalidate() } }
        func confirm(_ value: String?) async throws -> String {
            try await session.androidUtility(action: "location_cache", value: value, bundleID: nil)
        }

        try #require(try await confirm(nil) == "confirmed")
        let start = GeoLocation(latitude: 37.4219983, longitude: -122.084)
        try await session.setSimulatedLocation(start)
        try #require(try await confirm("37.4219983,-122.084") == "confirmed")
        let cabin = GeoLocation(latitude: 46.6944, longitude: 12.0853)
        try await session.playRoute([start, GeoLocation(latitude: 37.5, longitude: -122.0)], speed: 10)
        try await session.setSimulatedLocation(cabin)
        try #require(try await session.androidUtility(action: "location_fix", value: "46.6944,12.0853", bundleID: nil) == "confirmed")
        #expect(try await session.settings().simulatedLocation == cabin)
        try #require(try await session.runShell("cmd location set-location-enabled false").status == 0)
        await #expect(throws: DeviceError.operationFailed("Android could not confirm that Location is on.")) {
            try await confirm(nil)
        }
        try await session.setSimulatedLocation(start)
        try #require(try await confirm("37.4219983,-122.084") == "confirmed")
        try await session.setSimulatedLocation(nil)
        #expect(try await confirm(nil) == "confirmed")
    }
}
