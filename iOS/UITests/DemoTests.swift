import XCTest

/// The demo's made-up Mac, which needs no Mac and no network: it opens from the first screen, its
/// devices open like a real Mac's, and leaving it goes back to the first screen.
final class DemoTests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    @MainActor
    func testTheDemoOpensAndCloses() throws {
        let app = XCUIApplication()
        app.launch()

        let tryDemo = app.buttons["tryDemo"]
        XCTAssertTrue(tryDemo.waitForExistence(timeout: 10), "no Try the Demo button")
        tryDemo.tap()

        // The devices list, as for a real Mac.
        let iPhone = app.descendants(matching: .any)["device-iPhone 17 Pro"]
        XCTAssertTrue(iPhone.waitForExistence(timeout: 10), "the demo's devices are not listed")
        XCTAssertTrue(app.descendants(matching: .any)["device-iPad (A16)"].exists)
        XCTAssertTrue(app.navigationBars["Demo Mac"].exists)

        // The iPhone's mirror shows its picture; a button there says it is a demo.
        iPhone.tap()
        let mirror = app.descendants(matching: .any)["mirror"]
        XCTAssertTrue(mirror.waitForExistence(timeout: 10), "the mirror did not open")
        mirror.tap()
        app.buttons["home"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["notice"].waitForExistence(timeout: 5), "Home said nothing")

        // Back to the list, then out of the demo.
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(iPhone.waitForExistence(timeout: 10))
        app.buttons["macMenu"].tap()
        // A menu's items are found by their titles.
        let leave = app.buttons["Leave Demo"]
        XCTAssertTrue(leave.waitForExistence(timeout: 5))
        leave.tap()
        XCTAssertTrue(tryDemo.waitForExistence(timeout: 10), "leaving the demo did not go back to the first screen")
        XCTAssertFalse(app.descendants(matching: .any)["paired-Demo Mac"].exists, "the demo was kept as a paired Mac")
    }

    /// A shut-down demo device boots after a short wait and then shows its picture.
    @MainActor
    func testADemoDeviceBoots() throws {
        let app = XCUIApplication()
        app.launchArguments = ["-TetherDemo", "-TetherDevice", "iPhone 17"]
        app.launch()

        let boot = app.buttons["boot"]
        XCTAssertTrue(boot.waitForExistence(timeout: 10), "the shut-down device offers no Boot button")
        boot.tap()
        XCTAssertTrue(app.descendants(matching: .any)["mirror"].waitForExistence(timeout: 10), "the device did not boot")
        app.buttons["shutDown"].tap()
        XCTAssertTrue(boot.waitForExistence(timeout: 10), "the device did not shut down")
    }
}
