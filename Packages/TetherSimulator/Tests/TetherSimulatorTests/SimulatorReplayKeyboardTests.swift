import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherSimulator

// The keyboard and its accessory bar may still be moving after the field
// receives focus. Check the marker within the original observation window.
private struct KeyboardTransition {
    private var since: ContinuousClock.Instant?
    private(set) var confirmed = false

    mutating func stable(_ observed: Bool, at now: ContinuousClock.Instant = .now) -> Bool {
        guard observed, let since else {
            self.since = observed ? now : nil
            confirmed = false
            return false
        }
        // real-time: use the same settling interval as the live keyboard fixture.
        confirmed = since.duration(to: now) >= .milliseconds(2500)
        return confirmed
    }
}

struct SimulatorReplayKeyboardTests {
    @Test func keyboardNeedsAnUninterruptedFocusMarker() {
        var transition = KeyboardTransition()
        let start = ContinuousClock.now
        func ready(_ present: Bool, after delay: Duration) -> Bool {
            transition.stable(present, at: start + delay)
        }
        #expect(!ready(true, after: .zero))
        #expect(!ready(true, after: .milliseconds(2499)))
        #expect(!ready(false, after: .milliseconds(2500)))
        #expect(!ready(true, after: .seconds(3)))
        #expect(ready(true, after: .milliseconds(5500)))
        #expect(!ready(false, after: .seconds(6)))
        #expect(!transition.confirmed)
    }

    private func guest(command: String = "read", status: Int32 = 1, output: String = "", error: String = "") -> SimulatorGuest {
        let id = UUID().uuidString
        let simctl = Simctl(developerDirectory: URL(filePath: "/Developer")) { _, arguments, _, timeout in
            #expect(arguments == ["simctl", "spawn", id, "defaults", command, "com.apple.keyboard.preferences", "KeyboardLastUsed"])
            #expect(timeout == .seconds(2))
            return ProcessOutput(status: status, standardOutput: output, standardError: error)
        }
        return SimulatorGuest(simctl: simctl, udid: id)
    }

    @Test func aFailedGuestPreferenceReadDoesNotBlockTheNextSession() async {
        let attempts = Mutex(0)
        let setup = GuestPreparation { _ in
            let count = attempts.withLock { $0 += 1; return $0 }
            if count == 1 { throw DeviceError.timedOut("xcrun") }
            return true
        }
        let device = guest()
        #expect(await !setup.prepare(device))
        #expect(await setup.prepare(device))
        #expect(await !setup.prepare(device))
        #expect(attempts.withLock { $0 } == 2)
    }

    @Test func anExistingPreferenceIsStillCheckedOnlyOncePerDevice() async {
        let attempts = Mutex(0)
        let setup = GuestPreparation { _ in
            attempts.withLock { $0 += 1 }
            return false
        }
        let device = guest()
        #expect(await !setup.prepare(device))
        #expect(await !setup.prepare(device))
        #expect(attempts.withLock { $0 } == 1)
        #expect(await !setup.prepare(guest()))
        #expect(attempts.withLock { $0 } == 2)
    }

    @Test(.timeLimit(.minutes(1))) func anOldFailureCannotDiscardNewerPreparation() async {
        let attempts = Mutex(0)
        let (entered, started) = AsyncStream<Void>.makeStream()
        let (release, resume) = AsyncStream<Void>.makeStream()
        let setup = GuestPreparation { _ in
            let count = attempts.withLock { $0 += 1; return $0 }
            if count == 1 {
                started.finish()
                for await _ in release {}
                throw DeviceError.timedOut("xcrun")
            }
            return true
        }
        let device = guest()
        let old = Task { await setup.prepare(device) }
        for await _ in entered {}
        setup.forget(device.udid)
        #expect(await setup.prepare(device))
        resume.finish()
        #expect(await !old.value)
        #expect(await !setup.prepare(device))
        #expect(attempts.withLock { $0 } == 2)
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

// Compile the two apps on the host while the simulator is still off. Keeping swiftc
// out of the live session also keeps the time limits about interactions with iOS.
private let keyboardFixtures = ProcessInfo.processInfo.environment["TETHER_KEYBOARD_FIXTURES"].map {
    URL(filePath: $0, directoryHint: .isDirectory)
}
private let webFixtureIdentifier = "dev.tether.webfixture"

struct KeyboardFixturePreparationTests {
    @Test(.enabled(if: keyboardFixtures != nil && !LiveSimulator.enabled))
    func prepareKeyboardApps() async throws {
        let root = try #require(keyboardFixtures)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        _ = try await AccessibilityFixtureApp.build(in: root.appending(path: "native"))
        _ = try await AccessibilityFixtureApp.build(in: root.appending(path: "web"), identifier: webFixtureIdentifier, fixture: webTypingFixture)
        // Build the reader before the disposable VM has a running guest.
        let env = ProcessInfo.processInfo.environment
        if env["GITHUB_ACTIONS"] == "true" && env["RUNNER_ENVIRONMENT"] == "github-hosted" {
            _ = try await SimulatorAccessibilityHelper.ensureBuilt(in: SimulatorAccessibilityHelper.cacheDirectory)
        }
    }
}

private func keyboardApp(in scratch: URL, web: Bool) async throws -> URL {
    if let root = keyboardFixtures {
        let directory = root.appending(path: web ? "web" : "native")
        let app = directory.appending(path: "\(AccessibilityFixtureApp.name).app", directoryHint: .isDirectory)
        let bundle = try #require(Bundle(url: app))
        try #require(bundle.bundleIdentifier == (web ? webFixtureIdentifier : AccessibilityFixtureApp.bundleID))
        return app
    }
    if web {
        return try await AccessibilityFixtureApp.build(in: scratch, identifier: webFixtureIdentifier, fixture: webTypingFixture)
    }
    return try await AccessibilityFixtureApp.build(in: scratch)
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

    private func prepareForTyping(_ guest: SimulatorGuest) async throws {
        try await guest.spawn(["defaults", "write", "com.apple.keyboard.preferences", "DidShowContinuousPathIntroduction", "-bool", "YES"],
                              operation: "to skip the swipe typing introduction on the disposable simulator")
        // Prepare this new guest before UIKit and WebKit read their settings.
        for _ in 1...2 {
            await GuestPreparation.accessibility.prepare(guest)
            let enabled = try await guest.readBool(domain: SimulatorGuest.accessibilityDomain, key: "ApplicationAccessibilityEnabled")
            if enabled == true { return }
        }
        throw DeviceError.operationFailed("The test iPhone did not enable accessibility.")
    }

    // Check the guest preferences service before launching either keyboard fixture.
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

    // Opening the first keyboard on a hosted runner can take longer than
    // a normal tap. Check that separately in an installation with no edits.
    // The tests below still find and tap an unfocused field in a fresh app.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["TETHER_SIM_CHECK_KEYBOARD_START"] == "1"), .timeLimit(.minutes(5)))
    func checksTheFirstKeyboardInTheSimulator() async throws {
        try await requireDisposableDevice()
        let root = try #require(keyboardFixtures)
        let app = try await keyboardApp(in: root, web: false)
        try await SimulatorSessionLiveTests().withSession { session in
            try await prepareForTyping(session.guest)
            try #require(await session.startAccessibilityReader())
            try await session.installApp(at: app)
            var options = AppLaunchOptions()
            options.arguments = ["--check-typing", "--open-keyboard"]
            try await session.launchApp(bundleID: AccessibilityFixtureApp.bundleID, options: options)
            let deadline = ContinuousClock.now + .seconds(170)
            var presented = false
            var consecutive = 0
            while ContinuousClock.now < deadline {
                if !presented, let tree = try? await session.uiTree() {
                    presented = tree.flattened().contains { $0.identifier == "codeField" }
                }
                if presented {
                    let field = await session.pasteField()
                    consecutive = field?.identifier == "codeField" ? consecutive + 1 : 0
                    if consecutive == 3 { break }
                }
                // real-time: the simulator starts the keyboard and updates accessibility on its own clock.
                try await Task.sleep(for: .seconds(1))
            }
            try #require(consecutive == 3)
            try await session.uninstallApp(bundleID: AccessibilityFixtureApp.bundleID)
            // The first page also starts the simulator's WebKit processes.
            // Verify one fresh install without focus or edits before testing typing.
            let web = try await keyboardApp(in: root, web: true)
            try await session.installApp(at: web)
            try await session.launchApp(bundleID: webFixtureIdentifier, options: AppLaunchOptions())
            try await waitForWebState("webReady", in: session, within: .seconds(90))
            try await session.uninstallApp(bundleID: webFixtureIdentifier)
        }
    }

    @Test(.timeLimit(.minutes(3))) func distinguishesRejectedAndAcceptedTyping() async throws {
        try await requireDisposableDevice()
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-typing-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let app = try await keyboardApp(in: directory, web: false)
        try await SimulatorSessionLiveTests().withSession { session in
            try await prepareForTyping(session.guest)
            try await session.installApp(at: app)
            var options = AppLaunchOptions()
            options.arguments = ["--check-typing"]
            try await session.launchApp(bundleID: AccessibilityFixtureApp.bundleID, options: options)
            session.prepareForInput()
            let deadline = ContinuousClock.now + .seconds(30)
            var field: UIElement?
            while ContinuousClock.now < deadline {
                if let candidate = try? await session.uiTree().flattened().first(where: { $0.identifier == "codeField" }) {
                    let center = CGPoint(x: candidate.frame.midX, y: candidate.frame.midY)
                    if let hit = try? await session.accessibilityHitTest(at: center), hit.identifier == "codeField" {
                        field = candidate
                        break
                    }
                }
                // real-time: wait for the simulator to present the field at the hit point.
                try await Task.sleep(for: .milliseconds(300))
            }
            let frame = try #require(field).frame
            /// The tree once `accept` takes it, or the last one read when it never does.
            func elements(until accept: ([UIElement]) -> Bool) async throws -> [UIElement] {
                let deadline = ContinuousClock.now + .seconds(10)
                while true {
                    let found = try await session.uiTree().flattened()
                    if accept(found) || ContinuousClock.now >= deadline { return found }
                    // real-time: UIKit publishes the edited field to accessibility asynchronously.
                    try await Task.sleep(for: .milliseconds(100))
                }
            }
            try await session.tap(at: CGPoint(x: frame.midX, y: frame.midY))
            let focusDeadline = ContinuousClock.now + .seconds(10)
            var consecutive = 0
            while ContinuousClock.now < focusDeadline {
                let focused = await session.pasteField()
                consecutive = focused?.identifier == "codeField" ? consecutive + 1 : 0
                if consecutive == 3 { break }
                // real-time: the booted simulator updates accessibility focus on its own clock.
                try await Task.sleep(for: .milliseconds(250))
            }
            try #require(consecutive == 3)
            await #expect(throws: DeviceError.operationFailed("The focused field did not change after typing. Check the field before trying again.")) {
                try await session.typeText("0000")
            }
            // A warning alone cannot tell a refusal from a simulator still delivering key events.
            var transition = KeyboardTransition()
            let rejected = try await elements { tree in
                transition.stable(tree.contains { $0.identifier == "rejectedZeros4" } &&
                                  tree.contains { $0.identifier == "codeField" })
            }
            try #require(transition.confirmed)
            try #require(rejected.contains { $0.identifier == "rejectedZeros4" })
            try #require(rejected.contains { $0.identifier == "codeField" && ($0.value ?? "").isEmpty })
            try await session.typeText("1234")
            let code = try await elements { $0.contains { $0.identifier == "codeField" && $0.value == "1234" } }
                .first { $0.identifier == "codeField" }
            try #require(code?.value == "1234")
            try #require(session.directTyping?.bundles.contains(AccessibilityFixtureApp.bundleID) == true)
            // The delegate refuses '0'. It must see a single edit with the original value intact.
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.typeText("é0", route: .directReplace)
            }
            let refusal = try await elements { tree in
                tree.contains { $0.identifier == "refusedReplacement" } && tree.contains { $0.identifier == "codeField" }
            }
            try #require(refusal.contains { $0.identifier == "refusedReplacement" })
            let preserved = try #require(refusal.first { $0.identifier == "codeField" })
            try #require(preserved.value == "1234")
            let automatic = try #require(try await session.autoReplacementTarget("é00"))
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.replaceTextInApp("é00", target: automatic)
            }
            let unchanged = try await elements { $0.contains { $0.identifier == "codeField" && $0.value == "1234" } }
            try #require(unchanged.contains { $0.identifier == "codeField" && $0.value == "1234" })
            try await session.typeText("đổi", route: .directReplace)
            let changed = try await elements { $0.contains { $0.identifier == "codeField" && $0.value == "đổi" } }
            try #require(changed.contains { $0.identifier == "codeField" && $0.value == "đổi" })
            try await session.typeText("", route: .directReplace)
            let cleared = try await elements { $0.contains { $0.identifier == "codeField" && ($0.value ?? "").isEmpty } }
            try #require(cleared.contains { $0.identifier == "codeField" && ($0.value ?? "").isEmpty })
            try await session.typeText("1234", route: .direct)
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.typeText("é0")
            }
            let insertion = try await elements { tree in
                tree.contains { $0.identifier == "refusedInsertion" } && tree.contains { $0.identifier == "codeField" }
            }
            try #require(insertion.contains { $0.identifier == "refusedInsertion" })
            try #require(insertion.contains { $0.identifier == "codeField" && $0.value == "1234" })
            try await session.typeText("Đặng 東京🙂")
            let actual = try await elements { $0.contains { $0.identifier == "codeField" && $0.value == "1234Đặng 東京🙂" } }
                .first { $0.identifier == "codeField" }?.value
            #expect(actual == "1234Đặng 東京🙂")
            await #expect(throws: DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")) {
                try await session.typeText("é!")
            }
            let handled = try await elements { $0.contains { $0.identifier == "codeField" } }
            #expect(handled.first { $0.identifier == "codeField" }?.value == "handled")
            let previous = try #require(try await session.autoReplacementTarget("東京"))
            for name in ["secureField", "notesField", "boundField"] {
                let tree = try await elements { $0.contains { $0.identifier == name } }
                let target = try #require(tree.first { $0.identifier == name }).frame
                try await session.tap(at: CGPoint(x: target.midX, y: target.midY))
                // real-time: let UIKit move focus to fields that cannot expose verified text, including secure fields.
                try await Task.sleep(for: .milliseconds(500))
                if name == "secureField" {
                    // The secureAccepted marker below requires exactly the next insertion.
                    await #expect(throws: DeviceError.self) {
                        try await session.replaceTextInApp("東京", target: previous)
                    }
                }
                try await session.typeText("東京🙂")
                func accepted(_ element: UIElement) -> Bool {
                    switch name {
                    case "secureField": element.identifier == "secureAccepted"
                    case "boundField": element.identifier == "bindingAccepted"
                    default: element.identifier == name && element.value == "東京🙂"
                    }
                }
                let result = try await elements { $0.contains(where: accepted) }
                #expect(result.contains(where: accepted))
            }
            try await session.uninstallApp(bundleID: AccessibilityFixtureApp.bundleID)
        }
    }

    @Test(.timeLimit(.minutes(3))) func verifiesWebEditsInsideTheFocusedPage() async throws {
        try await requireDisposableDevice()
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-web-typing-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let identifier = webFixtureIdentifier
        let app = try await keyboardApp(in: directory, web: true)
        try await SimulatorSessionLiveTests().withSession { session in
            try #require(session.directTyping?.webBundles == [identifier])
            try await prepareForTyping(session.guest)
            try await session.installApp(at: app)
            try await session.launchApp(bundleID: identifier, options: AppLaunchOptions())
            session.prepareForInput()
            func waitFor(_ status: String) async throws {
                try await waitForWebState(status, in: session, within: .seconds(20))
            }
            try await waitFor("webReady")
            await #expect(throws: DeviceError.self) { try await session.typeText("unfocused") }
            try await session.tap(at: CGPoint(x: 112, y: 170))
            try await waitFor("webFocus")
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) { try await session.typeText("refuse") }
            await #expect(throws: Never.self) { try await session.typeText("accepted") }
            try await waitFor("webASCII")
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.typeText("refuse", route: .directReplace)
            }
            try await waitFor("webKept")
            await #expect(throws: Never.self) { try await session.typeText("1234", route: .directReplace) }
            try await waitFor("webDigits")
            let superseded = try #require(try await session.autoReplacementTarget("7890"))
            let automatic = try #require(try await session.autoReplacementTarget("4567"))
            await #expect(throws: DeviceError.self) {
                try await session.replaceTextInApp("7890", target: superseded)
            }
            try await session.replaceTextInApp("4567", target: automatic)
            try await waitFor("webAutomatic")
            await #expect(throws: DeviceError.self) {
                try await session.replaceTextInApp("4567", target: automatic)
            }
            await #expect(throws: Never.self) { try await session.typeText("5678", route: .directReplace) }
            try await waitFor("webSelected")
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.typeText("", route: .directReplace)
            }
            try await waitFor("webDeleteRefused")
            await #expect(throws: Never.self) { try await session.typeText("đổi", route: .directReplace) }
            try await waitFor("webReplaced")
            await #expect(throws: Never.self) { try await session.typeText("", route: .directReplace) }
            try await waitFor("webCleared")
            await #expect(throws: Never.self) { try await session.typeText("accepted", route: .direct) }
            try await waitFor("webASCII")
            await #expect(throws: Never.self) { try await session.typeText("Đặng 東京🙂") }
            try await waitFor("webUnicode")
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) { try await session.typeText("reset") }
            await #expect(throws: DeviceError.operationFailed(PasteField.typingWarning)) {
                try await session.typeText(String(repeating: "a", count: 32))
            }
            let previous = try #require(try await session.autoReplacementTarget("東京"))
            await #expect(throws: DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")) {
                try await session.typeText("redirect")
            }
            try await waitFor("notesFocus")
            await #expect(throws: DeviceError.self) {
                try await session.replaceTextInApp("東京", target: previous)
            }
            await #expect(throws: Never.self) { try await session.typeText("á\nβ") }
            try await waitFor("webNotes")
            try await session.tap(at: CGPoint(x: 112, y: 331))
            try await waitFor("passwordFocus")
            await #expect(throws: Never.self) { try await session.typeText("試験🙂") }
            try await waitFor("passwordAccepted")
            try await session.uninstallApp(bundleID: identifier)
        }
    }

    private func waitForWebState(_ status: String, in session: SimulatorSession, within limit: Duration) async throws {
        let deadline = ContinuousClock.now + limit
        var transition = KeyboardTransition()
        while ContinuousClock.now < deadline {
            let found = (try? await session.uiTree().flattened().contains { $0.identifier == status }) == true
            if status == "webFocus" ? transition.stable(found) : found { return }
            // real-time: WebKit reports its state through the fixture's accessibility labels.
            try await Task.sleep(for: .milliseconds(250))
        }
        throw DeviceError.operationFailed("Web fixture did not reach \(status)")
    }
}
