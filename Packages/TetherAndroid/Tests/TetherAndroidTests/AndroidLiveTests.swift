import CoreGraphics
import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

/// The whole path against a real emulator: boot, mirror, input, apps, settings and shutdown.
/// Runs only with `TETHER_ANDROID_LIVE_TESTS=1`, inside `Scripts/with-emulator.sh --no-boot`, which
/// holds the emulator slot, picks free ports, and stops the emulator whatever happens:
///
///     Scripts/heavy.sh swift build -j 8 --build-tests --package-path Packages/TetherAndroid
///     TETHER_ANDROID_LIVE_TESTS=1 Scripts/with-emulator.sh --no-boot TetherTest-Android \
///         Scripts/heavy.sh swift test -j 8 --package-path Packages/TetherAndroid --filter AndroidLiveTests
///
/// The AVD must exist (`tether-android create TetherTest-Android`). One emulator, so one test
/// that runs the steps in order; each step prints a line.
@Suite(
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_ANDROID_LIVE_TESTS"] == "1"
            && ProcessInfo.processInfo.environment["TETHER_EMULATOR_CONSOLE_PORT"] != nil,
        "set TETHER_ANDROID_LIVE_TESTS=1 and run inside Scripts/with-emulator.sh --no-boot"))
struct AndroidLiveTests {
    let environment = ProcessInfo.processInfo.environment

    @Test func endToEnd() async throws {
        let id = DeviceID(try #require(environment["TETHER_EMULATOR_AVD"]))
        let port = try #require(environment["TETHER_EMULATOR_CONSOLE_PORT"].flatMap(Int.init))
        let backend = AndroidBackend()
        let clock = ContinuousClock()

        // Boot, and see the state while it boots.
        let bootStart = clock.now
        let boot = Task { try await backend.boot(id, consolePort: port) }
        var sawBooting = false
        while !sawBooting && clock.now - bootStart < .seconds(60) {
            if try await backend.devices().first(where: { $0.id == id })?.state == .booting { sawBooting = true }
            try await Task.sleep(for: .milliseconds(100))
        }
        try await boot.value
        #expect(sawBooting)
        #expect(try await backend.devices().first { $0.id == id }?.state == .booted)
        step("boot", "booted in \(format(clock.now - bootStart)); reported booting while starting: \(sawBooting)")

        let session = try await backend.openAndroidSession(for: id)
        defer { Task { await session.invalidate() } }

        // First frame.
        let display = try #require(session.display)
        let frameStart = clock.now
        var frames = display.frames().makeAsyncIterator()
        let first = try #require(await frames.next())
        #expect(first.pixelSize == display.info.pixelSize)
        step("first frame", "\(Int(first.pixelSize.width))×\(Int(first.pixelSize.height)) after \(format(clock.now - frameStart))")

        // A tap that changes the screen: Settings › Display opens the Display page.
        _ = try await session.launchApp(bundleID: "com.android.settings", options: AppLaunchOptions(terminateRunning: true))
        let displayRow = try await waitForElement(session) { $0.label == "Display" }
        #expect(try await session.uiTree().first { $0.label == "Dark theme" } == nil)
        try await session.tap(at: displayRow.center)
        _ = try await waitForElement(session) { $0.label == "Dark theme" }
        step("tap", "tapped Display at \(displayRow.center); the tree now shows Dark theme")

        // Back returns to the Settings list.
        try await session.press(.back)
        _ = try await waitForElement(session) { $0.label == "Network & internet" }
        step("back", "back on the Settings list")

        // Typing into a field: Settings search.
        let search = try await waitForElement(session) { $0.label == "Search settings" }
        try await session.tap(at: search.center)
        let field = try await waitForElement(session) { $0.role == "TextField" }
        try await session.tap(at: field.center)
        try await session.typeText("tether")
        let typed = try await waitForElement(session) { $0.role == "TextField" && $0.value == "tether" }
        step("type", "the search field holds \"\(typed.value ?? "")\"")

        // Home.
        try await session.pressButton(.home)
        try await waitUntil { try await session.foregroundApp()?.bundleID.contains("launcher") == true }
        step("home", "\(try await session.foregroundApp()?.bundleID ?? "?") is in front")

        // Rotation (in Settings, which turns; the home screen stays portrait).
        _ = try await session.launchApp(bundleID: "com.android.settings", options: AppLaunchOptions(terminateRunning: true))
        _ = try await waitForElement(session) { $0.label == "Network & internet" }
        try await session.setOrientation(.landscapeLeft)
        #expect(try await session.readOrientation() == .landscapeLeft)
        try await Task.sleep(for: .seconds(1))
        let turned = try await session.screenshot()
        #expect(turned.pixelSize == display.info.pixelSize)
        let landscapeRow = try await waitForElement(session) { $0.label == "Network & internet" }
        // Frames are in native (portrait) points; a landscape row runs along the native height.
        #expect(landscapeRow.frame.height > landscapeRow.frame.width)
        try await session.setOrientation(.portrait)
        #expect(try await session.readOrientation() == .portrait)
        step("rotate", "landscapeLeft and back; the row's native frame while turned was \(landscapeRow.frame)")

        // Install, launch, stop and uninstall a small app.
        let apk = try #require(Bundle.module.url(forResource: "TetherTestApp", withExtension: "apk", subdirectory: "Fixtures"))
        let package = "dev.tether.testapp"
        try await session.installApp(at: apk)
        #expect(try await session.installedApps().contains { $0.bundleID == package })
        let pid = try await session.launchApp(bundleID: package, options: AppLaunchOptions())
        try await waitUntil { try await session.foregroundApp()?.bundleID == package }
        _ = try await waitForElement(session) { $0.label == "Tether Test" }
        try await session.terminateApp(bundleID: package)
        try await waitUntil { try await session.foregroundApp()?.bundleID != package }
        try await session.uninstallApp(bundleID: package)
        #expect(try await !session.installedApps().contains { $0.bundleID == package })
        step("apps", "installed, launched (pid \(pid.map(String.init) ?? "?")), stopped and uninstalled \(package)")

        // Settings, restored afterwards.
        let before = try await session.settings()
        var changed: [String] = []
        if await session.settingsSupport()[.appearance] == .supported {
            try await session.apply(.appearance(.dark))
            #expect(try await session.settings().appearance == .dark)
            try await session.apply(.appearance(before.appearance ?? .light))
            changed.append("dark mode")
        } else {
            // Android 10 and earlier: reported unsupported, and applying says so.
            await #expect(throws: DeviceError.self) { try await session.apply(.appearance(.dark)) }
            changed.append("dark mode refused as unsupported (API \(session.apiLevel))")
        }
        try await session.apply(.contentSize(.extraLarge))
        #expect(try await session.settings().contentSize == .extraLarge)
        try await session.apply(.contentSize(before.contentSize ?? .large))
        #expect(try await session.settings().contentSize == before.contentSize)
        // Android records GPS fixes while an app listens, so show a map first.
        try await session.openURL(URL(string: "geo:0,0")!)
        try await Task.sleep(for: .seconds(2))
        try await session.setSimulatedLocation(GeoLocation(latitude: 48.8584, longitude: 2.2945))
        // The fix reaches the location service's last known GPS location.
        var location = ""
        try await waitUntil {
            location = try await session.runShell("dumpsys location | grep -m1 'Location\\[gps'").output
            return location.contains("48.858")
        }
        try await session.setSimulatedLocation(nil)
        changed.append(contentsOf: ["text size", "location (\(location.trimmingCharacters(in: .whitespacesAndNewlines).prefix(60))…)"])
        step("settings", changed.joined(separator: ", "))

        // Logs.
        let logs = try await session.recentLogs(matching: .everything, last: .seconds(30), limit: 50)
        #expect(!logs.isEmpty)
        step("logs", "\(logs.count) recent lines; newest from \(logs.last?.process ?? "?")")

        await session.invalidate()

        // Shut down.
        let shutdownStart = clock.now
        try await backend.shutdown(id)
        try await waitUntil(timeout: .seconds(30)) { try await backend.devices().first { $0.id == id }?.state == .shutdown }
        #expect(AndroidSDK.runningEmulators().allSatisfy { $0.avdName != id.rawValue })
        step("shutdown", "stopped after \(format(clock.now - shutdownStart))")
    }

    // MARK: Helpers

    private func step(_ name: String, _ detail: String) {
        print("AndroidLiveTests ✔ \(name): \(detail)")
    }

    private func format(_ duration: Duration) -> String {
        String(format: "%.1f s", Double(duration.components.seconds) + Double(duration.components.attoseconds) / 1e18)
    }

    private func waitUntil(timeout: Duration = .seconds(15), _ condition: () async throws -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if (try? await condition()) == true { return }
            try await Task.sleep(for: .milliseconds(200))
        }
        Issue.record("timed out")
        throw CancellationError()
    }

    private func waitForElement(
        _ session: AndroidSession, timeout: Duration = .seconds(15), _ predicate: @escaping (UIElement) -> Bool
    ) async throws -> UIElement {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if let tree = try? await session.uiTree(), let element = tree.first(where: predicate) { return element }
            try await Task.sleep(for: .milliseconds(300))
        }
        Issue.record("no matching element on screen")
        throw CancellationError()
    }
}
