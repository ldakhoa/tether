import Foundation
import Testing
import TetherCore
@testable import TetherSimulator

struct SimulatorReplayKeyboardTests {
    private func guest(command: String = "read", status: Int32 = 1, output: String = "", error: String = "") -> SimulatorGuest {
        let id = UUID().uuidString
        let simctl = Simctl(developerDirectory: URL(filePath: "/Developer")) { _, arguments, _, timeout in
            #expect(arguments == ["simctl", "spawn", id, "defaults", command, "com.apple.keyboard.preferences", "KeyboardLastUsed"])
            #expect(timeout == .seconds(2))
            return ProcessOutput(status: status, standardOutput: output, standardError: error)
        }
        return SimulatorGuest(simctl: simctl, udid: id)
    }

    @Test func readsOnlyTheLastKeyboardWithoutAssumingItsLanguage() async throws {
        #expect(try await guest(status: 0, output: "ja_JP@sw=Kana").hasRecentKeyboard())
        #expect(try await guest(status: 0, output: "emoji").hasRecentKeyboard())
        try await guest(command: "delete", status: 0).resetRecentKeyboard()
        await #expect(throws: DeviceError.self) { try await guest(command: "delete", error: "denied").resetRecentKeyboard() }
    }

    @Test(arguments: [
        "defaults[123]\nThe domain/default pair of (com.apple.keyboard.preferences, KeyboardLastUsed) does not exist\n",
        "Error: Domain 'com.apple.keyboard.preferences' not found.",
        "Error: Could not find key 'KeyboardLastUsed' in domain 'com.apple.keyboard.preferences'.",
    ])
    func unselectedKeyboardIsAlreadyReady(message: String) async throws {
        #expect(try await !guest(error: message).hasRecentKeyboard())
    }

    @Test(arguments: ["", "Device not found.", "Could not find key", "Error: Domain 'other' not found.",
                      "The domain/default pair of (com.apple.keyboard.preferences, Other) does not exist"])
    func failedReadsCannotBeMistakenForAMissingPreference(message: String) async {
        await #expect(throws: DeviceError.self) { try await guest(error: message).hasRecentKeyboard() }
    }
}

@Suite(.enabled(if: LiveSimulator.enabled && ProcessInfo.processInfo.environment["TETHER_SIM_KEYBOARD_TESTS"] == "1"))
struct SimulatorReplayKeyboardLiveTests {
    @Test(.timeLimit(.minutes(2))) func resetsTheDisposableSimulatorsSelectionWithoutChangingLanguages() async throws {
        let environment = ProcessInfo.processInfo.environment
        let identifier = try #require(LiveSimulator.udid)
        try #require(environment["TETHER_ISOLATED_TEST_DEVICES"] == "1" && environment["TETHER_SIM_UDIDS"] == identifier)
        let device = try #require(try await SimulatorBackend().devices().first { $0.id.rawValue == identifier })
        try #require(device.name.hasPrefix("TetherTest-Flow-") && device.platform == .iOS && device.state == .booted)
        try await SimulatorSessionLiveTests().withSession { session in
            let original = try await session.guest.readDefault(domain: "-g", key: "AppleLanguages")
            try await session.guest.spawn(["defaults", "write", "com.apple.keyboard.preferences", "KeyboardLastUsed", "-string", "emoji"],
                                          operation: "to select a test keyboard")
            try #require(try await session.hasRecentKeyboard())
            try await session.resetRecentKeyboard()
            #expect(try await !session.hasRecentKeyboard())
            #expect(try await session.guest.readDefault(domain: "-g", key: "AppleLanguages") == original)
        }
    }
}
