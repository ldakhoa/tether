import XCTest

final class MissingTests: XCTestCase {
    @MainActor
    func testUnmetAssertion() {
        let app = XCUIApplication(bundleIdentifier: "com.example.LakesideDemo")
        app.launch()
        XCTAssertTrue(app.staticTexts["sign_in_title"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["not_on_this_page"].waitForExistence(timeout: 3))
    }
}
