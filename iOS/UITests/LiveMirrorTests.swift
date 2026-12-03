import XCTest

/// Drives the app against a running `tether-remote-host`. Skipped unless the host's address is
/// given: run with `TEST_RUNNER_TETHER_HOST=127.0.0.1:<port>`, `TEST_RUNNER_TETHER_CODE=<code>`,
/// `TEST_RUNNER_TETHER_DEVICE=<simulator name>` and optionally `TEST_RUNNER_TETHER_TAP=<x>,<y>`
/// (normalized, 0…1 across the mirrored screen) on the `xcodebuild test` command line.
final class LiveMirrorTests: XCTestCase {
    @MainActor
    func testPairMirrorAndTap() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let host = environment["TETHER_HOST"], let code = environment["TETHER_CODE"], let device = environment["TETHER_DEVICE"] else {
            throw XCTSkip("TETHER_HOST, TETHER_CODE and TETHER_DEVICE are not set")
        }
        let app = XCUIApplication()
        app.launchArguments = [
            "-TetherResetPairings", "-TetherShowStats",
            "-TetherHost", host, "-TetherPairCode", code, "-TetherDevice", device,
        ]
        app.launch()

        // Paired, connected, and the device is open.
        let mirror = app.descendants(matching: .any).matching(identifier: "mirror").firstMatch
        XCTAssertTrue(mirror.waitForExistence(timeout: 30), "the mirror did not appear")
        let stats = app.descendants(matching: .any).matching(identifier: "stats").firstMatch
        XCTAssertTrue(stats.waitForExistence(timeout: 20), "no frame statistics")
        attach(app.screenshot(), "1-mirroring")

        // Let frames flow for a while, then read the statistics.
        sleep(5)
        let before = stats.label
        print("TETHER-STATS before-tap: \(before)")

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
            sleep(3)
            attach(app.screenshot(), "2-after-tap")

            // Drag the opened screen up and down so frames flow, then read the statistics,
            // which cover the last few seconds.
            for _ in 0..<3 {
                mirror.swipeUp(velocity: .slow)
                mirror.swipeDown(velocity: .slow)
            }
            print("TETHER-STATS while-scrolling: \(stats.label)")
            attach(app.screenshot(), "3-after-scrolling")
        }

        // A Home press from the control bar.
        app.buttons["home"].firstMatch.tap()
        sleep(3)
        attach(app.screenshot(), "4-after-home")
        print("TETHER-STATS end: \(stats.label)")
    }

    @MainActor
    private func attach(_ screenshot: XCUIScreenshot, _ name: String) {
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
