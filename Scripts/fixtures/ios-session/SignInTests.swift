import XCTest

final class SignInTests: XCTestCase {
    @MainActor
    func testEmptyFields() throws {
        let app = XCUIApplication(bundleIdentifier: "com.example.LakesideDemo")
        app.launch()
        XCTAssertTrue(app.staticTexts["sign_in_title"].waitForExistence(timeout: 30))
        app.buttons["sign_in"].tap()
        XCTAssertTrue(app.staticTexts["sign_in_error"].waitForExistence(timeout: 10))
    }

    @MainActor
    func testFreshForm() throws {
        let app = XCUIApplication(bundleIdentifier: "com.example.LakesideDemo")
        app.launch()
        XCTAssertTrue(app.textFields["email"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.buttons["sign_in"].exists)
    }

    @MainActor
    func testNoError() throws {
        let app = XCUIApplication(bundleIdentifier: "com.example.LakesideDemo")
        app.launch()
        XCTAssertTrue(app.staticTexts["sign_in_title"].waitForExistence(timeout: 30))
        XCTAssertFalse(app.staticTexts["sign_in_error"].exists)
    }
}
