import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_ANDROID_TOUCH_LIVE_TESTS"] == "1"))
struct AndroidTouchLiveTests {
    @Test func checksBeforeTappingInBothOrientations() async throws {
        let environment = ProcessInfo.processInfo.environment
        let name = try #require(environment["TETHER_EMULATOR_AVD"])
        let pid = try #require(environment["TETHER_EMULATOR_PID"].flatMap(Int32.init))
        try #require(name.hasPrefix("TetherTest-"))
        let deadline = ContinuousClock.now + .seconds(120)
        while ContinuousClock.now < deadline {
            if let running = AndroidSDK.runningEmulators().first(where: { $0.avdName == name && $0.processID == pid }),
               await AndroidBackend.hasFinishedBooting(running) {
                let backend = AndroidBackend()
                let session = try await backend.openAndroidSession(for: DeviceID(name))
                defer { Task { await session.invalidate() } }
                try #require(session.serial == environment["TETHER_EMULATOR_SERIAL"])
                try await checkSettings(session)
                return
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        Issue.record("The isolated emulator did not finish booting.")
    }

    private func checkSettings(_ session: AndroidSession) async throws {
        func row(_ label: String, atRest: Bool = false) async throws -> UIElement {
            let deadline = ContinuousClock.now + .seconds(20)
            var previous: UIElement?
            while ContinuousClock.now < deadline {
                let tree = try await session.uiTree()
                let match = tree.first(where: { $0.label == label })
                if let match, !atRest || match == previous { return match }
                previous = match
                try await Task.sleep(for: .milliseconds(200))
            }
            throw DeviceError.timedOut("the Settings row \(label)")
        }

        try await session.pressButton(.home)
        _ = try await session.uiTree()
        _ = try await session.launchApp(bundleID: "com.android.settings", options: AppLaunchOptions())
        let network = try await row("Network & internet", atRest: true)
        let hit = try #require(try await session.accessibilityHit(at: network.center))
        try #require(hit.label == network.label && hit.identifier == network.identifier)
        try #require(hit.frame == network.frame)
        try await session.tap(at: network.center)
        _ = try await row("Airplane mode")
        try await session.press(.back)
        _ = try await row("Network & internet")
        try await session.setOrientation(.landscapeLeft)
        let turned = try await row("Network & internet", atRest: true)
        let landscape = try #require(try await session.accessibilityHit(at: turned.center))
        try #require(landscape.label == turned.label)
        try #require(landscape.identifier == turned.identifier)
        try #require(landscape.frame == turned.frame)
        try await session.tap(at: turned.center)
        try await session.setOrientation(.portrait)
        _ = try await row("Airplane mode")
        if session.apiLevel >= 33 {
            try await session.press(.back)
            let search = try await row("Search settings", atRest: true)
            await #expect(throws: DeviceError.self) { try await session.replaceText("not focused") }
            try await session.tap(at: search.center)
            let field = try #require(try await session.uiTree().first { $0.role == "TextField" })
            if !field.traits.contains("focused") { try await session.tap(at: field.center) }
            try #require(try await session.uiTree().first { $0.role == "TextField" && $0.traits.contains("focused") } != nil)
            try await session.replaceText("old query")
            #expect(try await session.uiTree().first { $0.role == "TextField" }?.value == "old query")
            let query = "한글 Tether 👩‍💻"
            try await session.replaceText(query)
            #expect(try await session.uiTree().first { $0.role == "TextField" }?.value == query)
            try await session.performIMEAction()
        }
    }
}
