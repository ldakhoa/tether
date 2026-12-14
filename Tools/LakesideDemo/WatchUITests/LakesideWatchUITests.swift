import XCTest

/// Lakeside for Apple Watch on a watch simulator: one test for each thing the README says the app
/// does. Every test keeps a screenshot of what it saw, named for the language and the content, and
/// the first one keeps the screen's accessibility elements beside its screenshot.
final class LakesideWatchUITests: XCTestCase {
    /// What the trip shows in one language: the accessibility label under each identifier.
    private struct Trip {
        let labels: [(identifier: String, label: String)]
        let saveLabel: String
        let saved: String
        let notSaved: String
    }

    private static let english = Trip(
        labels: [
            ("listing_title", "Lakeside Cabin"),
            ("location", "Dolomites, Italy"),
            ("trip_status", "Confirmed"),
            ("dates", "Dates, Jun 12 – 15"),
            ("trip_code", "Confirmation, LK-2048"),
        ],
        saveLabel: "Save to favorites", saved: "Saved", notSaved: "Not saved")

    private static let japanese = Trip(
        labels: [
            ("listing_title", "レイクサイド・キャビン"),
            ("location", "イタリア、ドロミテ"),
            ("trip_status", "確定済み"),
            ("dates", "日程, 6月12日〜15日"),
            ("trip_code", "予約番号, LK-2048"),
        ],
        saveLabel: "お気に入りに保存", saved: "保存済み", notSaved: "未保存")

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    // MARK: - The trip and its languages

    @MainActor
    func testShowsTheTripInEnglishByDefault() throws {
        let app = launch()
        assertShows(Self.english, saved: false, in: app)
        try keepElements(of: app, named: "en-top")
        keepWholeTrip(in: app, language: "en")
    }

    @MainActor
    func testShowsTheCabinPhoto() throws {
        let app = launch()
        let place = app.staticTexts["location"]
        XCTAssertTrue(place.waitForExistence(timeout: 10))
        let screenshot = XCUIScreen.main.screenshot()
        // The photo is decoration without an accessibility element, so it is looked for in the
        // pixels below the place name: a picture changes across a row, a plain fill does not.
        let width = app.windows.firstMatch.frame.width
        let ranges = try [15.0, 30.0, 45.0].map { below in
            try brightnessRange(of: screenshot, atHeight: place.frame.maxY + below, screenWidth: width)
        }
        XCTAssertGreaterThan(ranges.min() ?? 0, 40, "No photo below the place name: \(ranges)")
        keepScreenshot("en-photo")
    }

    @MainActor
    func testLanguageArgumentShowsJapaneseOnAnEnglishDevice() {
        let app = launch(["-LakesideLanguage", "ja"], deviceLanguage: "en")
        assertShows(Self.japanese, saved: false, in: app)
        keepWholeTrip(in: app, language: "ja")
    }

    @MainActor
    func testFollowsAJapaneseDeviceWithoutAnArgument() {
        let app = launch(deviceLanguage: "ja")
        assertShows(Self.japanese, saved: false, in: app)
        keepScreenshot("ja-device-top")
    }

    @MainActor
    func testSystemLanguageFollowsAJapaneseDevice() {
        let app = launch(["-LakesideLanguage", "system"], deviceLanguage: "ja")
        assertShows(Self.japanese, saved: false, in: app)
        keepScreenshot("ja-device-system-argument-top")
    }

    @MainActor
    func testLanguageArgumentShowsEnglishOnAJapaneseDevice() {
        let app = launch(["-LakesideLanguage", "en"], deviceLanguage: "ja")
        assertShows(Self.english, saved: false, in: app)
        keepScreenshot("en-on-japanese-device-top")
    }

    // MARK: - Save to favorites

    @MainActor
    func testFavoriteArgumentStartsSaved() {
        let app = launch(["-LakesideFavorite", "YES"])
        let button = app.buttons["save_favorite"]
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        XCTAssertEqual(button.value as? String, Self.english.saved)
        XCTAssertTrue(button.isSelected)
        scrollToShow(button, in: app)
        keepScreenshot("en-favorite-argument-saved")
    }

    @MainActor
    func testPressingSaveToFavoritesTogglesIt() {
        let app = launch()
        let button = app.buttons["save_favorite"]
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        scrollToShow(button, in: app)
        XCTAssertEqual(button.value as? String, Self.english.notSaved)
        XCTAssertFalse(button.isSelected)
        keepScreenshot("en-before-save")

        button.tap()
        wait(for: button, toHaveValue: Self.english.saved)
        XCTAssertTrue(button.isSelected)
        keepScreenshot("en-after-save")

        button.tap()
        wait(for: button, toHaveValue: Self.english.notSaved)
        XCTAssertFalse(button.isSelected)
    }

    @MainActor
    func testARelaunchForgetsTheFavorite() {
        let app = launch()
        let button = app.buttons["save_favorite"]
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        scrollToShow(button, in: app)
        button.tap()
        wait(for: button, toHaveValue: Self.english.saved)

        app.terminate()
        app.launch()
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        XCTAssertEqual(button.value as? String, Self.english.notSaved)
        keepScreenshot("en-relaunched")
    }

    // MARK: - The Digital Crown

    @MainActor
    func testTheCrownScrollsToSaveToFavorites() {
        let app = launch()
        let button = app.buttons["save_favorite"]
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        XCTAssertFalse(isFullyOnScreen(button, in: app), "The button should start below the screen")
        keepScreenshot("en-crown-before")

        scrollToShow(button, in: app)
        XCTAssertTrue(button.isHittable)
        keepScreenshot("en-crown-after")
    }

    // MARK: - Helpers

    /// Starts the app with Lakeside's launch arguments. `deviceLanguage` stands in for the
    /// device's language for this launch; without it the simulator's own is used.
    @MainActor
    private func launch(_ arguments: [String] = [], deviceLanguage: String? = nil) -> XCUIApplication {
        let app = XCUIApplication()
        if let deviceLanguage {
            app.launchArguments = [
                "-AppleLanguages", "(\(deviceLanguage))",
                "-AppleLocale", deviceLanguage == "ja" ? "ja_JP" : "en_US",
            ]
        }
        app.launchArguments += arguments
        app.launch()
        return app
    }

    /// Checks every text of the trip, and that the name, the place and the status are on the first
    /// screen, without scrolling.
    @MainActor
    private func assertShows(_ trip: Trip, saved: Bool, in app: XCUIApplication) {
        XCTAssertTrue(app.buttons["save_favorite"].waitForExistence(timeout: 10))
        for (identifier, label) in trip.labels {
            let labels = app.descendants(matching: .any).matching(identifier: identifier)
                .allElementsBoundByIndex.map(\.label)
            XCTAssertTrue(labels.contains(label), "\(identifier) reads \(labels), not \(label)")
            if ["listing_title", "location", "trip_status"].contains(identifier) {
                let element = app.descendants(matching: .any).matching(identifier: identifier).firstMatch
                XCTAssertTrue(isFullyOnScreen(element, in: app), "\(identifier) is not on the first screen")
            }
        }
        let button = app.buttons["save_favorite"]
        XCTAssertEqual(button.label, trip.saveLabel)
        XCTAssertEqual(button.value as? String, saved ? trip.saved : trip.notSaved)
    }

    /// Screenshots from the top of the trip to Save to favorites, a crown turn apart, so that
    /// every part of it is in one of them.
    @MainActor
    private func keepWholeTrip(in app: XCUIApplication, language: String) {
        keepScreenshot("\(language)-top")
        let button = app.buttons["save_favorite"]
        var part = 0
        while !isFullyOnScreen(button, in: app), part < 8 {
            turnCrown()
            part += 1
            keepScreenshot("\(language)-scrolled-\(part)")
        }
        XCTAssertTrue(isFullyOnScreen(button, in: app))
    }

    /// How far apart the darkest and the brightest pixel are (0 to 255) in the middle four fifths
    /// of one row of the screen.
    @MainActor
    private func brightnessRange(of screenshot: XCUIScreenshot, atHeight y: CGFloat, screenWidth: CGFloat) throws -> Int {
        let image = try XCTUnwrap(screenshot.image.cgImage)
        let scale = CGFloat(image.width) / screenWidth
        let row = CGRect(x: image.width / 10, y: Int(y * scale), width: image.width * 4 / 5, height: 1)
        let cropped = try XCTUnwrap(image.cropping(to: row))
        var pixels = [UInt8](repeating: 0, count: cropped.width)
        try pixels.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(
                CGContext(
                    data: buffer.baseAddress, width: cropped.width, height: 1, bitsPerComponent: 8,
                    bytesPerRow: cropped.width, space: CGColorSpaceCreateDeviceGray(),
                    bitmapInfo: CGImageAlphaInfo.none.rawValue))
            context.draw(cropped, in: CGRect(x: 0, y: 0, width: cropped.width, height: 1))
        }
        return Int(pixels.max() ?? 0) - Int(pixels.min() ?? 0)
    }

    @MainActor
    private func scrollToShow(_ element: XCUIElement, in app: XCUIApplication) {
        var turns = 0
        while !isFullyOnScreen(element, in: app), turns < 8 {
            turnCrown()
            turns += 1
        }
        XCTAssertTrue(isFullyOnScreen(element, in: app), "\(element) did not scroll onto the screen")
    }

    @MainActor
    private func turnCrown() {
        XCUIDevice.shared.rotateDigitalCrown(delta: 0.5)
        // The scroll settles after the turn ends.
        _ = XCTWaiter.wait(for: [expectation(description: "scroll settles").inverted()], timeout: 0.7)
    }

    @MainActor
    private func isFullyOnScreen(_ element: XCUIElement, in app: XCUIApplication) -> Bool {
        let screen = app.windows.firstMatch.frame
        return screen.contains(element.frame)
    }

    @MainActor
    private func wait(for element: XCUIElement, toHaveValue value: String) {
        let expectation = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == %@", value), object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [expectation], timeout: 5), .completed, "value is not \(value)")
    }

    @MainActor
    private func keepScreenshot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Keeps the screen's accessibility elements as JSON, named `<name>-elements`: the screen's
    /// size in points, and each element's type, label, value, identifier and frame in points, with
    /// an `index` and its parent's, in the order XCTest reads them.
    @MainActor
    private func keepElements(of app: XCUIApplication, named name: String) throws {
        var elements: [[String: Any]] = []
        func list(_ element: any XCUIElementSnapshot, parent: Int?, depth: Int) {
            let index = elements.count
            let frame = element.frame
            var entry: [String: Any] = [
                "index": index, "depth": depth, "type": Self.name(of: element.elementType),
                "frame": ["x": frame.minX, "y": frame.minY, "width": frame.width, "height": frame.height],
            ]
            if let parent { entry["parentIndex"] = parent }
            if !element.label.isEmpty { entry["label"] = element.label }
            if !element.identifier.isEmpty { entry["identifier"] = element.identifier }
            if let value = element.value as? String, !value.isEmpty { entry["value"] = value }
            elements.append(entry)
            for child in element.children { list(child, parent: index, depth: depth + 1) }
        }
        list(try app.snapshot(), parent: nil, depth: 0)
        let screen = app.windows.firstMatch.frame.size
        let description: [String: Any] = ["picture": name, "points": [screen.width, screen.height], "elements": elements]
        let attachment = XCTAttachment(
            data: try JSONSerialization.data(withJSONObject: description, options: [.prettyPrinted, .sortedKeys]),
            uniformTypeIdentifier: "public.json")
        attachment.name = "\(name)-elements"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// The names Tether gives the kinds of element Lakeside's watch screen has.
    private static func name(of type: XCUIElement.ElementType) -> String {
        switch type {
        case .application: "Application"
        case .window: "Window"
        case .navigationBar: "NavigationBar"
        case .scrollView: "ScrollView"
        case .staticText: "StaticText"
        case .button: "Button"
        case .image: "Image"
        default: "Other"
        }
    }
}

private extension XCTestExpectation {
    /// An expectation that is meant not to be met, to wait out its timeout.
    func inverted() -> XCTestExpectation {
        isInverted = true
        return self
    }
}
