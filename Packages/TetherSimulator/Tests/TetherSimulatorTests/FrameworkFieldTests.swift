import Foundation
import Testing
import TetherCore
@testable import TetherSimulator

@Suite(.enabled(if: LiveSimulator.enabled && ProcessInfo.processInfo.environment["TETHER_FIELD_FIXTURE"] != nil))
struct FrameworkFieldTests {
    @Test(.timeLimit(.minutes(3))) func editsFields() async throws {
        let environment = ProcessInfo.processInfo.environment
        let identifier = try #require(LiveSimulator.udid)
        try #require(environment["TETHER_ISOLATED_TEST_DEVICES"] == "1" && environment["TETHER_SIM_UDIDS"] == identifier)
        let device = try #require(try await SimulatorBackend().devices().first { $0.id.rawValue == identifier })
        try #require(device.name.hasPrefix("TetherTest-Flow-") && device.platform == .iOS && device.state == .booted)
        let app = URL(filePath: try #require(environment["TETHER_FIELD_FIXTURE"]))
        let bundle = "dev.tether.fieldtest"
        try await SimulatorSessionLiveTests().withSession { session in
            try #require(session.directTyping?.bundles == [bundle])
            try await session.guest.spawn(["defaults", "write", "com.apple.keyboard.preferences", "DidShowContinuousPathIntroduction", "-bool", "YES"],
                                          operation: "to skip the swipe typing introduction on the disposable simulator")
            try await session.installApp(at: app)
            try await session.launchApp(bundleID: bundle, options: AppLaunchOptions())
            func waitFor(_ description: String, matching: (UIElement) -> Bool) async throws -> UIElement {
                let deadline = ContinuousClock.now + .seconds(20)
                while ContinuousClock.now < deadline {
                    if let tree = try? await session.uiTree(), let match = tree.flattened().first(where: matching) { return match }
                    try await Task.sleep(for: .milliseconds(250))
                }
                throw DeviceError.operationFailed("Missing framework fixture element: \(description)")
            }
            func keyboardKeys() async throws -> Set<String> {
                let tree = try await session.uiTree()
                let keys = tree.flattened().filter { $0.role == "Button" && $0.center.y >= tree.frame.height * 0.35 }
                let names = keys.flatMap { [$0.identifier, $0.label] }.compactMap { $0?.lowercased() }
                return Set(names).intersection(["space", "delete", "shift", "more", "emoji", "dictation", "next keyboard"])
            }
            func focus(_ name: String) async throws {
                let field = try await waitFor(name) { $0.identifier == name && $0.role == "TextField" }
                if name == "plainField" { #expect(try await keyboardKeys().isEmpty) }
                try await session.tap(at: field.center)
                try await Task.sleep(for: .milliseconds(800))
                #expect(try await keyboardKeys().count >= 2)
            }
            let sample = "Đặng 東京🙂"
            try await focus("plainField")
            try await session.typeText(sample)
            let plain = try await waitFor("plain text") { $0.identifier == "plainField" && $0.value == sample }
            if environment["TETHER_FIELD_FRAMEWORK"] == "react-native" {
                #expect(plain.traits.contains("focused"))
                #expect(plain.traits.contains("nonSecure"))
                #expect(await session.pasteField()?.identifier == "plainField")
            }
            _ = try await waitFor("plain callback") { $0.label == "plainFieldAccepted" }

            try await focus("secureField")
            try await session.typeText(sample)
            _ = try await waitFor("secure callback") { $0.label == "secureFieldAccepted" }
            let secure = try await waitFor("secure trait") { $0.identifier == "secureField" && $0.traits.contains("secure") }
            #expect(!secure.traits.contains("nonSecure"))
            #expect(secure.value != sample)
            #expect(await session.pasteField() == nil)

            try await focus("digitsField")
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.typeText("é!")
            }
            try await session.typeText("é42")
            _ = try await waitFor("filtered digits") { $0.identifier == "digitsField" && $0.value == "42" }
            _ = try await waitFor("digits callback") { $0.label == "digitsFieldAccepted" }

            try await focus("moveField")
            await #expect(throws: DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")) {
                try await session.typeText(sample)
            }
            _ = try await waitFor("focus change callback") { $0.label == "moveFieldAccepted" }
            try await session.uninstallApp(bundleID: bundle)
        }
    }
}
