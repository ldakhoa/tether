import XCTest

@MainActor
final class FormTests: XCTestCase {
    let app = XCUIApplication()
    override func setUpWithError() throws {
        continueAfterFailure = false
        app.launch()
    }

    func testSignInFields() {
        XCTAssertTrue(app.staticTexts["sign_in_title"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.textFields["email"].exists)
        XCTAssertTrue(app.secureTextFields["password"].exists)
        XCTAssertTrue(app.buttons["sign_in"].exists)
    }
}
