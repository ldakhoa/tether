import UIKit
import XCTest

/// Pictures of the demo for the App Store, kept as attachments of the full screen. Skipped unless
/// `TEST_RUNNER_TETHER_STORE_SHOTS=1` is on the `xcodebuild test` command line. Run it on an
/// iPhone and on an iPad simulator of the sizes the store asks for, with the status bar
/// overridden (`xcrun simctl status_bar <udid> override --time 9:41 …`), and once more in dark
/// appearance (`xcrun simctl ui <udid> appearance dark`) for the dark pictures. Everything shown
/// is the demo's made-up Mac with the Lakeside sample app on its devices.
final class StoreScreenshotTests: XCTestCase {
    private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }

    override func setUpWithError() throws {
        continueAfterFailure = false
        guard ProcessInfo.processInfo.environment["TETHER_STORE_SHOTS"] != nil else {
            throw XCTSkip("TETHER_STORE_SHOTS is not set")
        }
    }

    @MainActor
    func testStoreScreenshots() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-TetherDemo"]
        app.launch()
        let any = app.descendants(matching: .any)
        let iPhone = any["device-iPhone 17 Pro"]
        XCTAssertTrue(iPhone.waitForExistence(timeout: 10))

        if !isPad {
            settle()
            shot("devices")
        }

        // Lakeside on the iPhone, then on the iPad.
        iPhone.tap()
        XCTAssertTrue(any["mirror"].waitForExistence(timeout: 10))
        settle()
        shot("iphone-mirror")
        back()
        any["device-iPad (A16)"].tap()
        XCTAssertTrue(any["mirror"].waitForExistence(timeout: 10))
        settle()
        shot("ipad-mirror")
        back()

        // A stopped device's actions, then its boot on the way.
        let stopped = any["device-iPhone 17"]
        stopped.press(forDuration: 1.2)
        XCTAssertTrue(app.buttons["Boot"].waitForExistence(timeout: 5))
        settle()
        shot("device-actions")
        app.buttons["Boot"].tap()
        sleep(1)
        shot("booting")

        // The watch, booted, on the iPad's larger screen.
        if isPad {
            sleep(2)
            let watch = any["device-Apple Watch Series 11 (46mm)"]
            watch.tap()
            let boot = app.buttons["boot"]
            XCTAssertTrue(boot.waitForExistence(timeout: 10))
            boot.tap()
            XCTAssertTrue(any["mirror"].waitForExistence(timeout: 10))
            settle()
            shot("watch-mirror")
        }
    }

    /// The single-column list's back button; beside the sidebar there is none to tap.
    @MainActor
    private func back() {
        guard !isPad else { return }
        XCUIApplication().navigationBars.buttons.element(boundBy: 0).tap()
    }

    private func settle() { sleep(2) }

    @MainActor
    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
