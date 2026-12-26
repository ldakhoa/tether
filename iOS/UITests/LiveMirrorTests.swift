import XCTest

/// Drives the app against a running `tether-remote-host`, on a Simulator or on a real iPhone or
/// iPad. Skipped unless a pairing code and a device are given, on the `xcodebuild test` command
/// line (every name below needs the `TEST_RUNNER_` prefix there):
///
///   TETHER_CODE=<code>        the six-digit pairing code the host printed
///   TETHER_DEVICE=<name>      the simulator to open, as the host lists it
///   TETHER_HOST=<host:port>   optional: connect to this address. Without it the app finds the
///                             Mac over Bonjour, as it does for a person, and a real phone needs
///                             the Mac's address on the Wi-Fi network (127.0.0.1 is the phone itself).
///   TETHER_TAP=<x>,<y>        optional: a point on the simulator's screen (0…1) to tap, then
///                             scroll the screen it opens
///   TETHER_ASPECT=<w/h>       optional: the simulator's width over height (default iPhone 17)
///
/// Each test pairs from scratch, so each needs a fresh code (`tether-remote-host --pair`).
/// `testPairWithLaunchArguments` hands the code to the app; `testPairByTypingTheCode` picks the
/// Mac from the list and types the code, which needs Bonjour. Both end by relaunching the app
/// without a code and reconnecting to the Mac it already knows.
final class LiveMirrorTests: XCTestCase {
    private let environment = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    func testPairWithLaunchArguments() throws {
        let (code, device) = try requireInputs()
        let app = XCUIApplication()
        app.launchArguments = ["-TetherResetPairings", "-TetherShowStats", "-TetherDevice", device, "-TetherPairCode", code]
            + hostArguments
        app.launch()
        acceptLocalNetworkPrompt()
        try exerciseMirror(app)
        try relaunchAndReconnect(device: device)
    }

    @MainActor
    func testPairByTypingTheCode() throws {
        let (code, device) = try requireInputs()
        let app = XCUIApplication()
        // No address and no code on the command line: the Mac must show up in the list by itself.
        app.launchArguments = ["-TetherResetPairings", "-TetherShowStats", "-TetherDevice", device]
        app.launch()
        acceptLocalNetworkPrompt()

        let started = Date()
        let mac = element(app, identifierPrefix: "mac-")
        XCTAssertTrue(mac.waitForExistence(timeout: 30), "no Mac was found over Bonjour")
        print("TETHER-STATS bonjour-found-after: \(String(format: "%.1f", Date().timeIntervalSince(started))) s")
        attach(app.screenshot(), "0-mac-found")
        mac.tap()

        let field = app.textFields["pairingCode"]
        XCTAssertTrue(field.waitForExistence(timeout: 10), "the pairing sheet did not open")
        field.typeText(code)
        app.buttons["pair"].tap()

        try exerciseMirror(app)
        try relaunchAndReconnect(device: device)
    }

    /// The Mac opens the pairing link on the device (`simctl openurl`, or `devicectl device process
    /// openURL` for a phone) once the app is up and this test prints TETHER-LINK-WAIT. Run with
    /// `TEST_RUNNER_TETHER_LINK_WAIT=1`; the code travels in the link, so TETHER_CODE is not needed.
    @MainActor
    func testPairByLink() throws {
        guard let device = environment["TETHER_DEVICE"], environment["TETHER_LINK_WAIT"] != nil else {
            throw XCTSkip("TETHER_DEVICE and TETHER_LINK_WAIT are not set")
        }
        let app = XCUIApplication()
        app.launchArguments = ["-TetherResetPairings", "-TetherShowStats", "-TetherDevice", device]
        app.launch()
        acceptLocalNetworkPrompt()
        // A link without addresses needs the Mac to have been found before Pair is tapped.
        _ = element(app, identifierPrefix: "mac-").waitForExistence(timeout: 3)
        print("TETHER-LINK-WAIT")
        fflush(stdout)
        let pair = app.buttons["Pair"]
        // Some systems ask "Open in Tether?" before handing a link to the app; answer that one
        // prompt, and only when it names Tether. Look for the prompt and the sheet together: waiting
        // for the sheet first cost the whole wait whenever the prompt was up.
        let alert = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.firstMatch
        let linkStarted = Date()
        var answered = false
        while !pair.exists, Date().timeIntervalSince(linkStarted) < 60 {
            if !answered, alert.exists, alert.label.contains("Tether") {
                print("TETHER-STATS system-prompt: \(alert.label)")
                let open = alert.buttons["Open"]
                if open.waitForExistence(timeout: 5) {
                    open.tap()
                    answered = true
                    print("TETHER-STATS system-prompt: tapped Open")
                }
            }
            _ = pair.waitForExistence(timeout: 0.5)
        }
        print("TETHER-STATS link-sheet-after: \(String(format: "%.1f", Date().timeIntervalSince(linkStarted))) s")
        if !pair.exists { attach(app.screenshot(), "0-no-link-sheet") }
        XCTAssertTrue(pair.exists, "opening the link did not show the pairing sheet")
        attach(app.screenshot(), "0-link-sheet")
        pair.tap()
        try exerciseMirror(app)
        try relaunchAndReconnect(device: device)
    }

    // MARK: Steps

    private func requireInputs() throws -> (code: String, device: String) {
        guard let code = environment["TETHER_CODE"], let device = environment["TETHER_DEVICE"] else {
            throw XCTSkip("TETHER_CODE and TETHER_DEVICE are not set")
        }
        return (code, device)
    }

    private var hostArguments: [String] {
        environment["TETHER_HOST"].map { ["-TetherHost", $0] } ?? []
    }

    /// Paired and connected, the device is open: frames flow, a tap, scrolling, Home.
    @MainActor
    private func exerciseMirror(_ app: XCUIApplication) throws {
        let mirror = app.descendants(matching: .any).matching(identifier: "mirror").firstMatch
        let waited = Date()
        XCTAssertTrue(mirror.waitForExistence(timeout: 45), "the mirror did not appear")
        print("TETHER-STATS mirror-after: \(String(format: "%.1f", Date().timeIntervalSince(waited))) s")
        let stats = app.descendants(matching: .any).matching(identifier: "stats").firstMatch
        XCTAssertTrue(stats.waitForExistence(timeout: 20), "no frame statistics")
        attach(app.screenshot(), "1-mirroring")

        // Let frames flow for a while, then read the statistics.
        sleep(5)
        print("TETHER-STATS at-rest: \(stats.label)")
        print("TETHER-STATS at-rest-active: \(statsValue(stats))")

        if let tap = environment["TETHER_TAP"] {
            let parts = tap.split(separator: ",").compactMap { Double($0) }
            XCTAssertEqual(parts.count, 2)
            // Map the normalized point onto the picture, which is aspect-fit inside the view.
            let frame = mirror.frame
            let aspect = Double(environment["TETHER_ASPECT"] ?? "") ?? (1206.0 / 2622.0)
            var width = frame.width
            var height = width / aspect
            if height > frame.height {
                height = frame.height
                width = height * aspect
            }
            let x = (frame.width - width) / 2 + parts[0] * width
            let y = (frame.height - height) / 2 + parts[1] * height
            mirror.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y)).tap()
            print("TETHER-STATS tapped-at: \(Date().timeIntervalSince1970)")
            sleep(3)
            attach(app.screenshot(), "2-after-tap")

            // Drag the opened screen up and down so frames flow, then read the statistics,
            // which cover the last few seconds.
            for _ in 0..<3 {
                mirror.swipeUp(velocity: .slow)
                mirror.swipeDown(velocity: .slow)
            }
            print("TETHER-STATS while-scrolling: \(statsValue(stats))")
            attach(app.screenshot(), "3-after-scrolling")
        }

        // A Home press from the control bar.
        app.buttons["home"].firstMatch.tap()
        print("TETHER-STATS home-at: \(Date().timeIntervalSince1970)")
        sleep(3)
        attach(app.screenshot(), "4-after-home")
        print("TETHER-STATS end: \(stats.label) | \(statsValue(stats))")
    }

    /// Quits the app, starts it again without a pairing code, and gets the mirror back using only
    /// what the first run stored: the Mac is chosen from "My Macs", or reached at once when an
    /// address was given.
    @MainActor
    private func relaunchAndReconnect(device: String) throws {
        let app = XCUIApplication()
        app.terminate()
        app.launchArguments = ["-TetherShowStats", "-TetherDevice", device] + hostArguments
        app.launch()
        let started = Date()
        if environment["TETHER_HOST"] == nil {
            let known = element(app, identifierPrefix: "paired-")
            XCTAssertTrue(known.waitForExistence(timeout: 20), "the paired Mac is not listed after relaunch")
            attach(app.screenshot(), "5-relaunched")
            // It turns tappable once Bonjour finds the Mac again.
            let available = NSPredicate(format: "isEnabled == true")
            expectation(for: available, evaluatedWith: known)
            waitForExpectations(timeout: 30)
            known.tap()
        }
        let mirror = app.descendants(matching: .any).matching(identifier: "mirror").firstMatch
        XCTAssertTrue(mirror.waitForExistence(timeout: 45), "the mirror did not come back after relaunch")
        print("TETHER-STATS reconnect-after: \(String(format: "%.1f", Date().timeIntervalSince(started))) s")
        let stats = app.descendants(matching: .any).matching(identifier: "stats").firstMatch
        XCTAssertTrue(stats.waitForExistence(timeout: 20))
        sleep(3)
        print("TETHER-STATS after-relaunch: \(stats.label) | \(statsValue(stats))")
        attach(app.screenshot(), "6-reconnected")
    }

    // MARK: Helpers

    /// The badge's label is the last second only; its value covers the last active seconds.
    @MainActor
    private func statsValue(_ badge: XCUIElement) -> String {
        (badge.value as? String) ?? "?"
    }

    @MainActor
    private func element(_ app: XCUIApplication, identifierPrefix: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", identifierPrefix)).firstMatch
    }

    /// On a real device the first launch asks to allow local network access. Answers only that
    /// prompt, and only when it shows up.
    @MainActor
    private func acceptLocalNetworkPrompt() {
        #if !targetEnvironment(simulator)
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let alert = springboard.alerts.firstMatch
        if alert.waitForExistence(timeout: 8), alert.label.localizedCaseInsensitiveContains("local network") {
            alert.buttons["Allow"].tap()
        }
        #endif
    }

    @MainActor
    private func attach(_ screenshot: XCUIScreenshot, _ name: String) {
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
