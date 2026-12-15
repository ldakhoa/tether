import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_ANDROID_FIELD_FIXTURE"] != nil))
struct AndroidFrameworkFieldTests {
    @Test(.timeLimit(.minutes(4))) func editsFields() async throws {
        let environment = ProcessInfo.processInfo.environment
        let name = try #require(environment["TETHER_EMULATOR_AVD"])
        let pid = try #require(environment["TETHER_EMULATOR_PID"].flatMap(Int32.init))
        let app = URL(filePath: try #require(environment["TETHER_ANDROID_FIELD_FIXTURE"]))
        try #require(name.hasPrefix("TetherTest-Flow-") && environment["TETHER_ISOLATED_TEST_DEVICES"] == "1")
        let deadline = ContinuousClock.now + .seconds(120)
        while ContinuousClock.now < deadline {
            if let running = AndroidSDK.runningEmulators().first(where: { $0.avdName == name && $0.processID == pid }),
               await AndroidBackend.hasFinishedBooting(running) {
                let session = try await AndroidBackend().openAndroidSession(for: DeviceID(name))
                defer { Task { await session.invalidate() } }
                try #require(session.serial == environment["TETHER_EMULATOR_SERIAL"])
                try await exercise(session, app: app)
                return
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        Issue.record("The isolated emulator did not finish booting.")
    }

    private func exercise(_ session: AndroidSession, app: URL) async throws {
        // Gboard can open its first-run stylus tutorial over the next field.
        // This emulator is created for one test and deleted immediately afterwards.
        let setting = try await session.adb.shell("settings put secure stylus_handwriting_enabled 0")
        try #require(setting.succeeded)
        try await session.pressButton(.home)
        try await session.installApp(at: app)
        _ = try await session.launchApp(bundleID: "dev.tether.fieldtest", options: AppLaunchOptions())
        func waitForField(_ name: String, focused: Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(30)
            var state = "missing"
            while ContinuousClock.now < deadline {
                let tree = try await session.uiTree()
                if let field = tree.first(where: { $0.identifier == name }) {
                    let hasFocus = field.traits.contains("focused")
                    state = "focus=\(hasFocus)"
                    do {
                        let shown = try await session.imeLayout().keyboard != nil
                        state += " keyboard=\(shown)"
                        if hasFocus == focused && shown == focused { return }
                    } catch DeviceError.operationFailed(let message) {
                        state += " " + message
                    }
                }
                try await Task.sleep(for: .milliseconds(250))
            }
            throw DeviceError.timedOut("Framework field \(name), expected focus and keyboard=\(focused), last read \(state)")
        }

        try await waitForField("plainField", focused: false)
        let sample = "Đặng 東京🙂"
        for name in ["plainField", "secureField", "digitsField", "moveField"] {
            let field = try #require(try await session.uiTree().first { $0.identifier == name })
            try await session.tap(at: field.center)
            try await waitForField(name, focused: true)
            let unconfirmed = DeviceError.operationFailed("Android did not confirm the action. Check the focused field before trying again.")
            switch name {
            case "digitsField":
                await #expect(throws: unconfirmed) { try await session.replaceText("é!") }
                let filtered = try await session.uiTree()
                #expect(filtered.first { $0.label == "digitsFieldAccepted" } == nil)
                await #expect(throws: unconfirmed) { try await session.replaceText("é42") }
            case "moveField":
                await #expect(throws: unconfirmed) { try await session.replaceText(sample) }
            default:
                try await session.replaceText(sample)
            }
            let result = try await session.uiTree()
            #expect(result.first { $0.label == name + "Accepted" } != nil)
            let edited = try #require(result.first { $0.identifier == name })
            #expect(edited.traits.contains("focused") == (name != "moveField"))
            if name == "secureField" {
                #expect(edited.traits.contains("secure"))
                #expect(edited.value == nil)
            } else {
                #expect(edited.value == (name == "digitsField" ? "42" : sample))
            }
        }
    }
}
