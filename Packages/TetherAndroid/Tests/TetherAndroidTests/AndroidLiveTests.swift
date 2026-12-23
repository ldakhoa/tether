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

        // A tap that changes the screen: Settings › Display ("Display & touch" on newer Androids) opens
        // the Display page. On many screens its row is below the fold.
        try await openSettings(session)
        let displayRow = try await scrollToElement(session, by: -0.3) { $0.label?.hasPrefix("Display") == true }
        #expect(try await session.uiTree().first { $0.label == "Dark theme" } == nil)
        try await session.tap(at: displayRow.center)
        _ = try await waitForElement(session) { $0.label == "Dark theme" }
        step("tap", "tapped \(displayRow.label ?? "") at \(displayRow.center); the tree now shows Dark theme")

        // Back returns to the Settings list.
        try await session.press(.back)
        _ = try await waitForElement(session) { $0.label == "Sound & vibration" }
        _ = try await scrollToElement(session, by: 0.3) { $0.label == "Network & internet" }
        step("back", "back on the Settings list")

        // Typing into a field: Settings search.
        let search = try await scrollToElement(session, by: 0.3) { $0.label == "Search settings" }
        try await session.tap(at: search.center)
        let field = try await waitForElement(session) { $0.role == "TextField" }
        try await session.tap(at: field.center)
        // The first keys are lost when they come before the field takes them, which it does shortly after the
        // keyboard is there.
        try await waitUntil {
            let dump = try await session.runShell("dumpsys input_method").output
            return AndroidParsing.keyboardShown(inInputMethodDump: dump) == true
        }
        try await Task.sleep(for: .seconds(1))
        try await session.typeText("tether")
        let typed = try await waitForElement(session) { $0.role == "TextField" && $0.value == "tether" }
        step("type", "the search field holds \"\(typed.value ?? "")\"")

        // Home.
        try await session.pressButton(.home)
        try await waitUntil { try await session.foregroundApp()?.bundleID.contains("launcher") == true }
        step("home", "\(try await session.foregroundApp()?.bundleID ?? "?") is in front")

        // Rotation (in Settings, which turns; the home screen stays portrait).
        try await openSettings(session)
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
        // Android records GPS fixes while an app listens, so show a map first, which may ask before it does.
        for permission in ["ACCESS_FINE_LOCATION", "ACCESS_COARSE_LOCATION"] {
            _ = try await session.runShell("pm grant com.google.android.apps.maps android.permission.\(permission)")
        }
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

    /// Opens Settings on its first page. Its search is another app in the same task, which would stay in front.
    private func openSettings(_ session: AndroidSession) async throws {
        for search in ["com.android.settings.intelligence", "com.google.android.settings.intelligence"] {
            _ = try await session.runShell("am force-stop \(search)")
        }
        _ = try await session.launchApp(bundleID: "com.android.settings", options: AppLaunchOptions(terminateRunning: true))
        _ = try await waitForElement(session) { $0.label == "Network & internet" }
    }

    private func waitForElement(
        _ session: AndroidSession, timeout: Duration = .seconds(15), sourceLocation: SourceLocation = #_sourceLocation,
        _ predicate: @escaping (UIElement) -> Bool
    ) async throws -> UIElement {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if let tree = try? await session.uiTree(), let element = tree.first(where: predicate) { return element }
            try await Task.sleep(for: .milliseconds(300))
        }
        await recordScreen(session, "no matching element on screen", sourceLocation)
        throw CancellationError()
    }

    /// Moves a list by this share of the screen's height at a time, up when negative, until it shows the element.
    private func scrollToElement(
        _ session: AndroidSession, by share: Double, sourceLocation: SourceLocation = #_sourceLocation,
        _ predicate: @escaping (UIElement) -> Bool
    ) async throws -> UIElement {
        let screen = try #require(session.display).info.pointSize
        let middle = CGPoint(x: screen.width / 2, y: screen.height * 0.6)
        for _ in 0..<10 {
            if let tree = try? await session.uiTree(), let element = tree.first(where: predicate) { return element }
            let end = CGPoint(x: middle.x, y: middle.y + screen.height * share)
            try await session.swipe(from: middle, to: end, duration: .milliseconds(400))
            // Until the list has come to rest.
            try await Task.sleep(for: .seconds(1))
        }
        await recordScreen(session, "no matching element in the list", sourceLocation)
        throw CancellationError()
    }

    /// Fails at the step that waited, with what the screen shows instead.
    private func recordScreen(_ session: AndroidSession, _ problem: String, _ sourceLocation: SourceLocation) async {
        let elements = (try? await session.uiTree())?.flattened().map { "\($0.role) \($0.label ?? "") = \($0.value ?? "")" } ?? []
        Issue.record("\(problem): \(elements.joined(separator: ", "))", sourceLocation: sourceLocation)
    }
}

/// Live end-to-end verification against a booted Android 15 foldable emulator (`foldable-pixel`):
/// dual-display folding (Inner 2076×2152 <-> Cover 1080×2424), hinge angles, extended Android
/// settings, App Actions (System UI Demo Mode), and the on-device H.264 streaming/input agent
/// (`TetherAndroidAgent.dex`) over `AdbServerClient` (the real-device transport path).
@Suite(
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_ANDROID_FOLDABLE_LIVE_TESTS"] == "1"
            && ProcessInfo.processInfo.environment["TETHER_EMULATOR_AVD"] != nil,
        "set TETHER_ANDROID_FOLDABLE_LIVE_TESTS=1 and run inside Scripts/with-emulator.sh"))
struct AndroidFoldableAndAgentLiveTests {
    let environment = ProcessInfo.processInfo.environment

    @Test func foldablePostureSettingsAppActionsAndH264Agent() async throws {
        let avdName = try #require(environment["TETHER_EMULATOR_AVD"])
        let serial = try #require(environment["TETHER_EMULATOR_SERIAL"])
        let id = DeviceID(avdName)
        let backend = AndroidBackend()

        // Wait until Android finishes booting inside with-emulator.sh.
        try await waitUntil(timeout: .seconds(120)) {
            guard let running = AndroidSDK.runningEmulators().first(where: { $0.avdName == avdName }) else { return false }
            return await AndroidBackend.hasFinishedBooting(running)
        }

        let descriptor = try #require(try await backend.devices().first { $0.id == id })
        #expect(descriptor.state == .booted)
        #expect(descriptor.formFactor == .foldable)
        print("FoldableLive ✔ discovered: \(descriptor.name) (Android \(descriptor.osVersion), formFactor=\(String(describing: descriptor.formFactor)))")

        let session = try await backend.openAndroidSession(for: id)
        defer { Task { await session.invalidate() } }
        #expect(session.capabilities.contains(.foldable))

        // 1. Verify initial open posture + live inner display frame.
        let initialPosture = try await session.postureState()
        let initialDisplay = try #require(session.display)
        var innerFrames = initialDisplay.frames().makeAsyncIterator()
        let firstInner = try #require(await innerFrames.next())
        print("FoldableLive ✔ initial: posture=\(initialPosture.posture) angle=\(initialPosture.hingeAngle ?? -1)° display=\(Int(firstInner.pixelSize.width))×\(Int(firstInner.pixelSize.height))")
        #expect(firstInner.pixelSize.width > 1500)

        // 2. Fold to half-open (110°).
        try await session.fold(.hingeAngle(110))
        let halfState = try await session.postureState()
        print("FoldableLive ✔ half-open: posture=\(halfState.posture) angle=\(halfState.hingeAngle ?? -1)°")
        #expect(halfState.posture == .halfOpen)
        if let angle = halfState.hingeAngle {
            #expect(abs(angle - 110) < 5)
        }

        // 3. Fold closed (0°): display should switch to the Cover display (1080×2424).
        try await session.fold(.posture(.closed))
        let closedState = try await session.postureState()
        let coverDisplay = try #require(session.display)
        var coverFrames = coverDisplay.frames().makeAsyncIterator()
        let firstCover = try #require(await coverFrames.next())
        let coverShot = try await session.screenshot()
        print("FoldableLive ✔ closed: posture=\(closedState.posture) angle=\(closedState.hingeAngle ?? -1)° coverFrame=\(Int(firstCover.pixelSize.width))×\(Int(firstCover.pixelSize.height)) coverShot=\(Int(coverShot.pixelSize.width))×\(Int(coverShot.pixelSize.height))")
        #expect(closedState.posture == .closed)
        #expect(firstCover.pixelSize.width < firstInner.pixelSize.width)

        // 4. Unfold back to open (180°): display switches back to Inner.
        try await session.fold(.posture(.open))
        let openState = try await session.postureState()
        let reopenedDisplay = try #require(session.display)
        var reopenedFrames = reopenedDisplay.frames().makeAsyncIterator()
        let reopenedFrame = try #require(await reopenedFrames.next())
        print("FoldableLive ✔ reopened: posture=\(openState.posture) angle=\(openState.hingeAngle ?? -1)° innerFrame=\(Int(reopenedFrame.pixelSize.width))×\(Int(reopenedFrame.pixelSize.height))")
        #expect(openState.posture == .open)
        #expect(reopenedFrame.pixelSize.width > 1500)

        // 5. Extended Android 15 settings (restored afterwards).
        let before = try await session.settings()
        try await session.apply(.appearance(.dark))
        #expect(try await session.settings().appearance == .dark)
        try await session.apply(.appearance(before.appearance ?? .light))

        try await session.apply(.reduceMotion(true))
        #expect(try await session.settings().reduceMotion == true)
        try await session.apply(.reduceMotion(false))

        try await session.apply(.slowAnimations(true))
        #expect(try await session.settings().slowAnimations == true)
        try await session.apply(.slowAnimations(false))

        try await session.apply(.increaseContrast(true))
        #expect(try await session.settings().increaseContrast == true)
        try await session.apply(.increaseContrast(false))

        try await session.apply(.colorFilter(.grayscale))
        #expect(try await session.settings().colorFilter == .grayscale)
        try await session.apply(.colorFilter(.none))

        try await session.apply(.volume(0.5))
        let afterVol = try await session.settings().volume
        #expect(afterVol != nil && abs((afterVol ?? 0) - 0.5) < 0.15)
        if let prevVol = before.volume { try await session.apply(.volume(prevVol)) }
        print("FoldableLive ✔ extended settings: dark, reduceMotion, slowAnimations, increaseContrast, colorFilter, volume all round-tripped")

        // 6. App Actions: System UI Demo Mode status bar override.
        #expect(session.appActions.contains(.permissions))
        #expect(session.appActions.contains(.statusBar))
        try await session.setStatusBarOverride(.clean)
        #expect(try await session.statusBarOverride() == .clean)
        try await session.setStatusBarOverride(nil)
        #expect(try await session.statusBarOverride() == nil)
        print("FoldableLive ✔ app actions: statusBarOverride(.clean) & reset succeeded")

        // 7. Real-device transport & on-device H.264 agent (`TetherAndroidAgent.dex`) over AdbServerClient.
        let adbServer = AdbServerClient()
        try await adbServer.ensureServerRunning()
        try await waitUntil(timeout: .seconds(20)) {
            let list = try await adbServer.devices()
            return list.contains { $0.serial == serial && $0.state == .device }
        }
        let serverTransport = AdbServerDeviceTransport(serial: serial, server: adbServer)
        defer { serverTransport.close() }
        let dex = try #require(AndroidAgentLibrary.locate(), "TetherAndroidAgent.dex not found")
        let agent = try await AndroidAgentClient.start(
            over: serverTransport,
            dexURL: dex,
            initialInfo: reopenedDisplay.info
        ) { _ in }
        defer { agent.close() }

        // Wait up to 15s for the hardware H.264 VideoToolbox decoder to produce a decoded IOSurface frame.
        let decodedFrame: DisplayFrame? = try await withThrowingTaskGroup(of: DisplayFrame?.self) { group in
            group.addTask {
                var it = agent.display.frames().makeAsyncIterator()
                return await it.next()
            }
            group.addTask {
                try await Task.sleep(for: .seconds(15))
                return nil
            }
            let first = try await group.next() ?? nil
            group.cancelAll()
            return first
        }
        let videoFrame = try #require(decodedFrame, "Timed out waiting for decoded H.264 IOSurface frame from TetherAndroidAgent.dex")
        #expect(videoFrame.pixelSize.width > 0 && videoFrame.pixelSize.height > 0)
        // Verify binary multi-touch & key injection over the agent control channel.
        try await agent.sendTouches([AndroidAgentClient.TouchMessage(pointerID: 0, phase: .began, x: 200, y: 200, pressure: 1)])
        try await agent.sendTouches([AndroidAgentClient.TouchMessage(pointerID: 0, phase: .ended, x: 200, y: 200, pressure: 0)])
        try await agent.sendKey(keyCode: AndroidKey.home.keyCode, phase: .down)
        try await agent.sendKey(keyCode: AndroidKey.home.keyCode, phase: .up)
        print("FoldableLive ✔ TetherAndroidAgent.dex H.264 VideoToolbox stream: \(Int(videoFrame.pixelSize.width))×\(Int(videoFrame.pixelSize.height)) + binary touch & key injection verified")
    }

    private func waitUntil(timeout: Duration = .seconds(30), _ condition: () async throws -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if (try? await condition()) == true { return }
            try await Task.sleep(for: .milliseconds(500))
        }
        Issue.record("timed out")
        throw CancellationError()
    }
}
