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

@Suite(.serialized, .enabled(if: LiveSimulator.enabled && ProcessInfo.processInfo.environment["TETHER_SIM_KEYBOARD_TESTS"] == "1"))
struct SimulatorReplayKeyboardLiveTests {
    private func requireDisposableDevice() async throws {
        let environment = ProcessInfo.processInfo.environment
        let identifier = try #require(LiveSimulator.udid)
        try #require(environment["TETHER_ISOLATED_TEST_DEVICES"] == "1" && environment["TETHER_SIM_UDIDS"] == identifier)
        let device = try #require(try await SimulatorBackend().devices().first { $0.id.rawValue == identifier })
        try #require(device.name.hasPrefix("TetherTest-Flow-") && device.platform == .iOS && device.state == .booted)
    }

    @Test(.timeLimit(.minutes(3))) func distinguishesRejectedAndAcceptedTyping() async throws {
        try await requireDisposableDevice()
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-typing-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let app = try await AccessibilityFixtureApp.build(in: directory)
        try await SimulatorSessionLiveTests().withSession { session in
            try await session.installApp(at: app)
            var options = AppLaunchOptions()
            options.arguments = ["--check-typing"]
            try await session.launchApp(bundleID: AccessibilityFixtureApp.bundleID, options: options)
            let deadline = ContinuousClock.now + .seconds(30)
            var field: UIElement?
            while ContinuousClock.now < deadline {
                field = try? await session.uiTree().flattened().first { $0.identifier == "codeField" }
                if field != nil { break }
                try await Task.sleep(for: .milliseconds(300))
            }
            let frame = try #require(field).frame
            try await session.tap(at: CGPoint(x: frame.midX, y: frame.midY))
            try await Task.sleep(for: .seconds(1))
            try #require(await session.pasteField()?.identifier == "codeField")
            await #expect(throws: DeviceError.operationFailed("The focused field did not change after typing. Check the field before trying again.")) {
                try await session.typeText("0000")
            }
            try await session.typeText("1234")
            try await Task.sleep(for: .milliseconds(500))
            let code = try await session.uiTree().flattened().first { $0.identifier == "codeField" }
            #expect(code?.value == "1234")
            try #require(session.directTyping?.bundles == [AccessibilityFixtureApp.bundleID])
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.typeText("é0")
            }
            try await session.typeText("Đặng 東京🙂")
            try await Task.sleep(for: .milliseconds(500))
            let actual = try await session.uiTree().flattened().first { $0.identifier == "codeField" }?.value
            #expect(actual == "1234Đặng 東京🙂")
            await #expect(throws: DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")) {
                try await session.typeText("é!")
            }
            let handled = try await session.uiTree().flattened().first { $0.identifier == "codeField" }
            #expect(handled?.value == "handled")
            for name in ["secureField", "notesField", "boundField"] {
                let tree = try await session.uiTree().flattened()
                let target = try #require(tree.first { $0.identifier == name }).frame
                try await session.tap(at: CGPoint(x: target.midX, y: target.midY))
                try await Task.sleep(for: .milliseconds(500))
                try await session.typeText("東京🙂")
                try await Task.sleep(for: .milliseconds(500))
                let result = try await session.uiTree().flattened()
                if name == "secureField" {
                    #expect(result.contains { $0.identifier == "secureAccepted" })
                } else if name == "boundField" {
                    #expect(result.contains { $0.identifier == "bindingAccepted" })
                } else {
                    #expect(result.contains { $0.identifier == name && $0.value == "東京🙂" })
                }
            }
            try await session.uninstallApp(bundleID: AccessibilityFixtureApp.bundleID)
        }
    }

    @Test(.timeLimit(.minutes(2))) func resetsTheDisposableSimulatorsSelectionWithoutChangingLanguages() async throws {
        try await requireDisposableDevice()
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
