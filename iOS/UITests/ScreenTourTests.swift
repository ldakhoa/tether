import UIKit
import XCTest

/// Walks through the app's screens and keeps a picture of each, for reviewing the UI. Skipped
/// unless `TEST_RUNNER_TETHER_TOUR=1`. Run against `tether-remote-host --demo --pair --name
/// TetherTest-UI-Mac` (fake devices: a booted iPhone, a shut-down iPad), with names as below and
/// the `TEST_RUNNER_` prefix on the `xcodebuild test` command line:
///
///   TETHER_TOUR=1             run the tour
///   TETHER_CODE=<code>        the host's pairing code
///   TETHER_MAC=<name>         the host's name (default TetherTest-UI-Mac)
///   TETHER_HOST=<host:port>   (testTourSplitView) the host's address
///
/// The tour prints TETHER-LINK-WAIT when the Mac should open the pairing link on this device, and
/// TETHER-STOP-HOST when it should stop the host (to show the reconnect banner). Pictures are
/// attachments named after the state they show; nothing is copied or pasted.
final class ScreenTourTests: XCTestCase {
    private let environment = ProcessInfo.processInfo.environment
    private var macName: String { environment["TETHER_MAC"] ?? "TetherTest-UI-Mac" }

    override func setUpWithError() throws {
        continueAfterFailure = false
        guard environment["TETHER_TOUR"] != nil else { throw XCTSkip("TETHER_TOUR is not set") }
    }

    /// No Mac on the network: the empty list, and the scanner's sheet on a device without a camera.
    @MainActor
    func testTourNoMac() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-TetherResetPairings"]
        app.launch()
        XCTAssertTrue(app.buttons["scan"].waitForExistence(timeout: 10))
        attach(app, "01-macs-empty")
        app.buttons["scan"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["scannerUnavailable"].waitForExistence(timeout: 10))
        attach(app, "05-scanner-unavailable")
        app.buttons["Cancel"].tap()
    }

    /// Everything with the demo host running.
    @MainActor
    func testTourWithMac() throws {
        guard let code = environment["TETHER_CODE"] else { throw XCTSkip("TETHER_CODE is not set") }
        let app = XCUIApplication()
        app.launchArguments = ["-TetherResetPairings"]
        app.launch()

        // The pairing link, opened by the Mac.
        print("TETHER-LINK-WAIT")
        fflush(stdout)
        let pair = app.buttons["Pair"]
        let prompt = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.firstMatch
        let started = Date()
        while !pair.exists, Date().timeIntervalSince(started) < 60 {
            if prompt.exists, prompt.label.contains("Tether"), prompt.buttons["Open"].exists { prompt.buttons["Open"].tap() }
            _ = pair.waitForExistence(timeout: 0.5)
        }
        XCTAssertTrue(pair.exists, "the link sheet did not open")
        sleep(1)
        attach(app, "04-link-sheet")
        app.buttons["Cancel"].tap()

        // Macs nearby, then the code sheet: empty, a wrong code, the right one.
        let mac = app.buttons["mac-\(macName)"]
        XCTAssertTrue(mac.waitForExistence(timeout: 30), "the Mac was not found")
        sleep(1)
        attach(app, "02-macs-nearby")
        mac.tap()
        let field = app.textFields["pairingCode"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        sleep(1)
        attach(app, "03-pairing-sheet")
        field.typeText(code == "000000" ? "111111" : "000000")
        app.buttons["pair"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["pairingError"].waitForExistence(timeout: 20), "no pairing error shown")
        sleep(1)
        attach(app, "03b-pairing-error")
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 6) + code)
        app.buttons["pair"].tap()

        // The devices, the boot prompt, the live mirror.
        let iPad = app.descendants(matching: .any)["device-Fake iPad"]
        XCTAssertTrue(iPad.waitForExistence(timeout: 30), "no devices")
        sleep(1)
        attach(app, "08-devices")
        iPad.tap()
        XCTAssertTrue(app.buttons["boot"].waitForExistence(timeout: 10))
        attach(app, "09-boot-prompt")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        app.descendants(matching: .any)["device-Fake iPhone"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["mirror"].waitForExistence(timeout: 20))
        sleep(3)
        attach(app, "10-mirror")

        // A paired Mac after a relaunch, and forgetting it (cancelled).
        app.terminate()
        app.launchArguments = ["-TetherDemoDeviceFailure", "-TetherDevice", "Fake iPad"]
        app.launch()
        let known = app.buttons["paired-\(macName)"]
        XCTAssertTrue(known.waitForExistence(timeout: 20))
        expectation(for: NSPredicate(format: "isEnabled == true"), evaluatedWith: known)
        waitForExpectations(timeout: 30)
        sleep(1)
        attach(app, "06-paired-mac")
        known.swipeLeft()
        app.buttons["Forget"].firstMatch.tap()
        sleep(1)
        attach(app, "06b-forget-confirmation")
        let cancel = app.buttons["Cancel"].firstMatch
        // A popover has no Cancel button: tap outside it, low in the list, away from the question.
        if cancel.exists { cancel.tap() } else { app.coordinate(withNormalizedOffset: CGVector(dx: 0.08, dy: 0.97)).tap() }
        _ = known.waitForExistence(timeout: 5)
        sleep(1)

        // A boot that fails (on purpose, -TetherDemoDeviceFailure).
        known.tap()
        let boot = app.buttons["boot"]
        // The first tap may only close the swiped row.
        if !boot.waitForExistence(timeout: 5) { known.tap() }
        XCTAssertTrue(boot.waitForExistence(timeout: 30))
        boot.tap()
        XCTAssertTrue(app.descendants(matching: .any)["deviceFailure"].waitForExistence(timeout: 10))
        sleep(1)
        attach(app, "12-boot-failure")

        // The Mac goes away: the reconnect banner over the devices.
        app.navigationBars.buttons.element(boundBy: 0).tap()
        print("TETHER-STOP-HOST")
        fflush(stdout)
        XCTAssertTrue(app.descendants(matching: .any)["connectionBanner"].waitForExistence(timeout: 30))
        sleep(1)
        attach(app, "11-reconnect-banner")

        // With the Mac gone: the paired Mac's row, then connecting to an address that never answers.
        app.terminate()
        app.launchArguments = []
        app.launch()
        XCTAssertTrue(known.waitForExistence(timeout: 20))
        sleep(1)
        attach(app, "06c-paired-mac-away")
        app.terminate()
        app.launchArguments = ["-TetherHost", "10.255.255.1:9"]
        app.launch()
        sleep(2)
        attach(app, "07-connecting")
    }

    /// iPad: the devices beside the mirror. Pairs with the code and address given.
    @MainActor
    func testTourSplitView() throws {
        guard let code = environment["TETHER_CODE"], let host = environment["TETHER_HOST"] else {
            throw XCTSkip("TETHER_CODE and TETHER_HOST are not set")
        }
        let app = XCUIApplication()
        app.launchArguments = ["-TetherResetPairings", "-TetherPairCode", code, "-TetherHost", host, "-TetherDevice", "Fake iPhone"]
        app.launch()
        XCTAssertTrue(app.descendants(matching: .any)["mirror"].waitForExistence(timeout: 30))
        sleep(3)
        attach(app, "13-ipad-split-mirror")
        app.descendants(matching: .any)["device-Fake iPad"].tap()
        XCTAssertTrue(app.buttons["boot"].waitForExistence(timeout: 10))
        attach(app, "13b-ipad-split-boot")
    }

    /// The device list on its own, for reviewing its rows: pairs with the code and address given
    /// and opens no device. On iPad (turned to landscape, so the list sits beside the mirror) it
    /// then selects Fake iPhone to show the selection. Also reads:
    ///
    ///   TETHER_APPEARANCE=dark    name the pictures for Dark Mode (set the simulator's appearance first:
    ///                             `xcrun simctl ui <udid> appearance dark`)
    ///   TETHER_LARGE_TEXT=1       at the largest accessibility text size
    @MainActor
    func testTourDeviceList() throws {
        guard let code = environment["TETHER_CODE"], let host = environment["TETHER_HOST"] else {
            throw XCTSkip("TETHER_CODE and TETHER_HOST are not set")
        }
        let dark = environment["TETHER_APPEARANCE"] == "dark"
        let large = environment["TETHER_LARGE_TEXT"] != nil
        let iPad = UIDevice.current.userInterfaceIdiom == .pad
        if iPad { XCUIDevice.shared.orientation = .landscapeLeft }
        let suffix = (dark ? "-dark" : "-light") + (large ? "-large" : "")

        let app = XCUIApplication()
        app.launchArguments = ["-TetherResetPairings", "-TetherPairCode", code, "-TetherHost", host]
        if large {
            app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        }
        app.launch()
        // Any row: at the largest text size the list's later rows are not made until scrolled to.
        let row = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'device-'")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 30), "no devices")
        sleep(1)
        attach(app, "14-device-list\(suffix)")

        // The filter, where the list has one.
        let filter = app.searchFields.firstMatch
        if filter.waitForExistence(timeout: 2) {
            filter.tap()
            filter.typeText("iP")
            sleep(1)
            attach(app, "14c-device-list-filter\(suffix)")
            // iPhone puts Cancel beside the field; on iPad the field only has its clear button.
            let cancel = app.buttons["Cancel"].firstMatch
            if cancel.exists { cancel.tap() } else { filter.buttons.firstMatch.tap() }
        }

        if iPad {
            app.descendants(matching: .any)["device-Fake iPhone"].tap()
            XCTAssertTrue(app.descendants(matching: .any)["mirror"].waitForExistence(timeout: 20))
            sleep(3)
            attach(app, "14b-device-list-selected\(suffix)")
        }
    }

    @MainActor
    private func attach(_ app: XCUIApplication, _ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
