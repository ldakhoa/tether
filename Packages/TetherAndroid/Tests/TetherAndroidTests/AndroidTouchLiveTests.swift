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

    /// A touch map read between two hierarchy reads of a still screen leaves the second read as
    /// it would have been without it.
    private func checkTouchMapKeepsTheHierarchy(_ session: AndroidSession, at point: CGPoint) async throws {
        var before = try await session.uiTree()
        for _ in 0..<20 {
            let again = try await session.uiTree()
            if again == before { break }
            before = again
            try await Task.sleep(for: .milliseconds(200))
        }
        for _ in 0..<3 {
            _ = try await session.accessibilityHit(at: point)
            #expect(try await session.uiTree() == before)
        }
    }

    /// A row under the notification shade is hit as something else that holds the point, which
    /// the tools refuse as covered.
    private func checkCoveredRow(_ session: AndroidSession, _ row: UIElement) async throws {
        _ = try await session.adb.shell("cmd statusbar expand-notifications", timeout: .seconds(5))
        defer { Task { _ = try? await session.adb.shell("cmd statusbar collapse", timeout: .seconds(5)) } }
        func isRow(_ element: UIElement?) -> Bool { element?.label == row.label && element?.frame == row.frame }
        func hitRow(until done: (UIElement?) -> Bool) async throws -> UIElement? {
            let deadline = ContinuousClock.now + .seconds(10)
            while true {
                _ = try await session.uiTree()
                let hit = try await session.accessibilityHit(at: row.center)
                if done(hit) || ContinuousClock.now >= deadline { return hit }
                try await Task.sleep(for: .milliseconds(100))
            }
        }
        let hit = try #require(try await hitRow(until: { $0 != nil && !isRow($0) }))
        #expect(hit.frame.contains(row.center))
        #expect(hit.label != row.label || hit.frame != row.frame)
        _ = try await session.adb.shell("cmd statusbar collapse", timeout: .seconds(5))
        _ = try await hitRow(until: isRow)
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
        // Waits until Settings has finished drawing its first screen: the row is there and two
        // reads in a row return the same whole tree, so nothing is still being laid out.
        func firstScreen(with label: String) async throws -> UIElement {
            let deadline = ContinuousClock.now + .seconds(20)
            var previous: UIElement?
            while ContinuousClock.now < deadline {
                let tree = try await session.uiTree()
                if tree == previous, let match = tree.first(where: { $0.label == label }) { return match }
                previous = tree
                try await Task.sleep(for: .milliseconds(200))
            }
            throw DeviceError.timedOut("the first Settings screen")
        }
        // The search field appears, and takes focus, a moment after "Search settings" is tapped.
        func textField(focused: Bool = false, within limit: Duration = .seconds(10)) async throws -> UIElement? {
            let deadline = ContinuousClock.now + limit
            while ContinuousClock.now < deadline {
                let tree = try await session.uiTree()
                if let field = tree.first(where: { $0.role == "TextField" && (!focused || $0.traits.contains("focused")) }) {
                    return field
                }
                try await Task.sleep(for: .milliseconds(200))
            }
            return nil
        }

        try await session.pressButton(.home)
        _ = try await session.uiTree()
        _ = try await session.launchApp(bundleID: "com.android.settings", options: AppLaunchOptions())
        let network = try await firstScreen(with: "Network & internet")
        let hit = try #require(try await session.accessibilityHit(at: network.center))
        try #require(hit.label == network.label && hit.identifier == network.identifier)
        try #require(hit.frame == network.frame)
        try await checkTouchMapKeepsTheHierarchy(session, at: network.center)
        try await checkCoveredRow(session, network)
        _ = try await row("Network & internet", atRest: true)
        try await session.tap(at: network.center)
        _ = try await firstScreen(with: "Airplane mode")
        // Compare a real switch and its hit without changing any setting.
        let tree = try await session.uiTree()
        let control = try #require(tree.first { $0.role == "Switch" && $0.traits.contains("checkable") })
        let switchHit = try #require(try await session.accessibilityHit(at: control.center))
        try #require(switchHit.role == control.role && switchHit.frame == control.frame)
        try #require(switchHit.identifier == control.identifier && switchHit.label == control.label)
        try #require(control.value == "0" || control.value == "1")
        #expect(switchHit.traits.contains("checkable"))
        #expect(switchHit.value == control.value)
        try await session.press(.back)
        _ = try await row("Network & internet")
        try await session.setOrientation(.landscapeLeft)
        let turned = try await row("Network & internet", atRest: true)
        // The touch map shows windows as drawn, so during the rotation animation it can see the
        // row scaled while the hierarchy already has its final frame. Wait for it to settle.
        var landscape = try #require(try await session.accessibilityHit(at: turned.center))
        let settle = ContinuousClock.now + .seconds(2)
        while landscape.frame != turned.frame, ContinuousClock.now < settle {
            try await Task.sleep(for: .milliseconds(100))
            _ = try await session.uiTree()
            landscape = try #require(try await session.accessibilityHit(at: turned.center))
        }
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
            let field = try #require(try await textField())
            if try await textField(focused: true, within: .seconds(3)) == nil {
                try await session.tap(at: field.center)
                try #require(try await textField(focused: true) != nil)
            }
            try await session.replaceText("old query")
            #expect(try await session.uiTree().first { $0.role == "TextField" }?.value == "old query")
            let query = "한글 Tether 👩‍💻"
            try await session.replaceText(query)
            #expect(try await session.uiTree().first { $0.role == "TextField" }?.value == query)
            try await session.performIMEAction()
        }
    }
}
