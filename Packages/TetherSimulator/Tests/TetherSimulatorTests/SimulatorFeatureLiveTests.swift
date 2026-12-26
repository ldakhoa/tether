import CoreGraphics
import Foundation
import ImageIO
import Testing
import TetherCore

@testable import TetherSimulator

/// Live tests of the app, data, diagnostics, management, display, settings, location and input
/// features, against the simulator in `TETHER_SIM_UDID` with the fixture app. Each test installs
/// the fixture when it is missing, so they can run alone with `--filter`.
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct SimulatorFeatureLiveTests {
    static let fixture = FixtureBuild()

    /// Builds the fixture once per test run.
    actor FixtureBuild {
        private var app: URL?
        func url() async throws -> URL {
            if let app { return app }
            let built = try await FixtureApp.build(in: temporaryDirectory())
            app = built
            return built
        }
    }

    func withSession(_ body: (SimulatorSession) async throws -> Void) async throws {
        let session = try await LiveSimulator.backend().openSimulatorSession(for: DeviceID(try #require(LiveSimulator.udid)))
        do {
            try await body(session)
        } catch {
            await session.invalidate()
            throw error
        }
        await session.invalidate()
    }

    func ensureFixture(_ session: SimulatorSession) async throws {
        if try await session.installedApps().contains(where: { $0.bundleID == FixtureApp.bundleID }) { return }
        try await session.installApp(at: try await Self.fixture.url())
    }

    func launchFixture(_ session: SimulatorSession) async throws {
        try await ensureFixture(session)
        _ = try await session.launchApp(bundleID: FixtureApp.bundleID, options: AppLaunchOptions(terminateRunning: true))
        _ = try await element(id: "tap-target", in: session)
    }

    /// The first element with this accessibility identifier that `accept` takes, waiting for the
    /// tree to catch up with the screen.
    func element(id: String, in session: SimulatorSession, seconds: Int = 10, where accept: (UIElement) -> Bool = { _ in true }) async throws -> UIElement {
        var last: UIElement?
        for _ in 0..<(seconds * 2) {
            if let found = try await session.uiTree().flattened().first(where: { $0.identifier == id && $0.frame.height > 0 }) {
                last = found
                if accept(found) { return found }
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        Issue.record("Element \(id) never matched; last seen: \(String(describing: last?.label ?? last?.value))")
        throw DeviceError.timedOut("waiting for \(id)")
    }

    func text(of element: UIElement) -> String { element.label ?? element.value ?? "" }

    func simctl(_ arguments: [String]) async throws -> ProcessOutput {
        try await Subprocess.run(URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl"] + arguments, timeout: .seconds(120))
    }

    // MARK: Apps

    @Test func installsAndChecksTheAppThenReportsItsFlagsAndIcon() async throws {
        try await withSession { session in
            if try await session.installedApps().contains(where: { $0.bundleID == FixtureApp.bundleID }) {
                try await session.uninstallApp(bundleID: FixtureApp.bundleID)
            }
            try await session.installApp(at: try await Self.fixture.url())
            let app = try #require(try await session.installedApps().first { $0.bundleID == FixtureApp.bundleID })
            #expect(app.isDeveloperApp)
            #expect(app.isRemovable)
            #expect(!app.isSystemApp)
            let settings = try #require(try await session.installedApps().first { $0.bundleID == "com.apple.Preferences" })
            #expect(!settings.isDeveloperApp)

            let icon = try #require(try await session.appIcon(bundleID: FixtureApp.bundleID))
            let source = try #require(CGImageSourceCreateWithData(icon as CFData, nil))
            #expect(CGImageSourceCreateImageAtIndex(source, 0, nil)?.width == 120)
            #expect(try await session.appIcon(bundleID: "com.apple.Preferences") != nil)
        }
    }

    @Test func refusesToInstallWhatIsNotAnApp() async throws {
        try await withSession { session in
            let folder = temporaryDirectory().appending(path: "Empty.app")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            await #expect(throws: DeviceError.self) { try await session.installApp(at: folder) }
        }
    }

    @Test func uninstallsAndRefusesSystemApps() async throws {
        try await withSession { session in
            try await ensureFixture(session)
            try await session.uninstallApp(bundleID: FixtureApp.bundleID)
            #expect(try await !session.installedApps().contains { $0.bundleID == FixtureApp.bundleID })
            await #expect(throws: DeviceError.self) { try await session.uninstallApp(bundleID: "com.apple.Preferences") }
            await #expect(throws: DeviceError.self) { try await session.uninstallApp(bundleID: FixtureApp.bundleID) }
            try await ensureFixture(session)
        }
    }

    // MARK: App data

    @Test func downloadsAndReplacesTheAppsData() async throws {
        try await withSession { session in
            try await launchFixture(session)  // writes Documents/fixture.txt
            let folder = temporaryDirectory()
            let package = try await session.downloadAppData(bundleID: FixtureApp.bundleID, to: folder)
            #expect(package.pathExtension == "xcappdata")
            let note = package.appending(path: "AppData/Documents/fixture.txt")
            #expect(try String(contentsOf: note, encoding: .utf8) == "fixture data\n")
            #expect(FileManager.default.fileExists(atPath: package.appending(path: "AppDataInfo.plist").path))

            try Data("replaced\n".utf8).write(to: note)
            try await session.replaceAppData(bundleID: FixtureApp.bundleID, with: package)
            #expect(try await session.foregroundApp()?.bundleID != FixtureApp.bundleID, "replacing stops the app first")
            let container = try await simctl(["get_app_container", try #require(LiveSimulator.udid), FixtureApp.bundleID, "data"])
            let path = container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
            #expect(try String(contentsOf: URL(filePath: path).appending(path: "Documents/fixture.txt"), encoding: .utf8) == "replaced\n")
            await #expect(throws: DeviceError.self) { try await session.replaceAppData(bundleID: "com.apple.Preferences", with: package) }
        }
    }

    // MARK: Crash reports and logs

    @Test func aCrashShowsUpAsThisDevicesReport() async throws {
        try await withSession { session in
            try await launchFixture(session)
            let before = Set(try await session.diagnosticReports().map(\.id))
            let crash = try await element(id: "crash", in: session)
            try await session.tap(at: CGPoint(x: crash.frame.midX, y: crash.frame.midY))
            var report: DiagnosticReport?
            for _ in 0..<60 where report == nil {
                try await Task.sleep(for: .seconds(1))
                report = try await session.diagnosticReports().first { !before.contains($0.id) && $0.processName == FixtureApp.name }
            }
            let found = try #require(report, "no new crash report within 60 s")
            #expect(found.kind == .crash)
            #expect(found.bundleID == FixtureApp.bundleID)
            let contents = String(decoding: try await session.readDiagnosticReport(found.id), as: UTF8.self)
            #expect(contents.contains(try #require(LiveSimulator.udid)))
            try await session.deleteDiagnosticReport(found.id)
            #expect(try await !session.diagnosticReports().contains { $0.id == found.id })
            await #expect(throws: DeviceError.self) { try await session.readDiagnosticReport("/etc/hosts") }
        }
    }

    @Test func streamsAndReadsBackTheFixturesLog() async throws {
        try await withSession { session in
            if LiveSimulator.sandbox != nil {
                #expect(!session.capabilities.contains(.logs))
                await #expect(throws: DeviceError.unsupported("reading logs in the simulator sandbox")) {
                    try await session.recentLogs(matching: .everything, last: .seconds(120), limit: 50)
                }
                #expect(session.runningLogChildren == 0)
                return
            }
            try await ensureFixture(session)
            let filter = LogFilter(subsystem: FixtureApp.subsystem, messageContains: "fixture launched")
            let reader = Task { () -> LogEntry? in
                for try await entry in session.logStream(matching: filter) { return entry }
                return nil
            }
            for _ in 0..<20 where session.runningLogChildren == 0 { try await Task.sleep(for: .milliseconds(100)) }
            // `log stream` takes a moment to attach, so the app is launched again until an entry arrives.
            let launches = Task {
                while !Task.isCancelled {
                    _ = try await session.launchApp(bundleID: FixtureApp.bundleID, options: AppLaunchOptions(terminateRunning: true))
                    try await Task.sleep(for: .seconds(2))
                }
            }
            defer { launches.cancel() }
            let timeout = Task { try await Task.sleep(for: .seconds(30)); reader.cancel() }
            let streamed = try await reader.value
            timeout.cancel()
            launches.cancel()
            _ = await launches.result
            let entry = try #require(streamed, "no streamed entry within 30 s")
            #expect(entry.process == FixtureApp.name)
            #expect(entry.level == .notice)
            for _ in 0..<30 where session.runningLogChildren > 0 { try await Task.sleep(for: .milliseconds(100)) }
            #expect(session.runningLogChildren == 0, "ending the stream ends log stream")

            let recent = try await session.recentLogs(matching: filter, last: .seconds(120), limit: 50)
            #expect(recent.contains { $0.message.contains("fixture launched") })
            #expect(session.runningLogChildren == 0)
        }
    }

    @Test func invalidatingTheSessionEndsItsLogStreams() async throws {
        let session = try await LiveSimulator.backend().openSimulatorSession(for: DeviceID(try #require(LiveSimulator.udid)))
        if LiveSimulator.sandbox != nil {
            await #expect(throws: DeviceError.unsupported("reading logs in the simulator sandbox")) {
                for try await _ in session.logStream(matching: .everything) { Issue.record("Unexpected log in a sandbox") }
            }
            #expect(session.runningLogChildren == 0)
            await session.invalidate()
            return
        }
        let (entries, arrived) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let reader = Task {
            defer { arrived.finish() }
            for try await _ in session.logStream(matching: .everything) { arrived.yield() }
        }
        for _ in 0..<50 where session.runningLogChildren == 0 { try await Task.sleep(for: .milliseconds(100)) }
        #expect(session.runningLogChildren == 1)
        let patience = Task { try await Task.sleep(for: .seconds(30)); arrived.finish() }
        var first = entries.makeAsyncIterator()
        #expect(await first.next() != nil, "no streamed entry within 30 s")
        patience.cancel()
        await session.invalidate()
        let finished = Task { try await Task.sleep(for: .seconds(10)); reader.cancel() }
        try await reader.value
        finished.cancel()
        #expect(session.runningLogChildren == 0)
    }

    // MARK: Device management

    @Test func createsRenamesAndDeletesASimulator() async throws {
        let backend = SimulatorBackend()
        #expect(backend.supportsDeviceManagement)
        let catalog = try await backend.catalog()
        let current = try #require(try await backend.devices().first { $0.id.rawValue == LiveSimulator.udid })
        let runtime = try #require(catalog.runtimes.first { $0.platform == .iOS && !$0.supportedTemplateIDs.isEmpty })
        let template = try #require(catalog.templates.first { runtime.supportedTemplateIDs.contains($0.id) })
        let unsupported = catalog.templates.first { !runtime.supportedTemplateIDs.contains($0.id) }
        if let unsupported {
            await #expect(throws: DeviceError.self) { _ = try await backend.createDevice(name: "TetherTest-Bad", templateID: unsupported.id, runtimeID: runtime.id) }
        }
        #expect(current.state == .booted)

        let created = try await backend.createDevice(name: "TetherTest-Throwaway", templateID: template.id, runtimeID: runtime.id)
        do {
            #expect(created.name == "TetherTest-Throwaway")
            #expect(created.state == .shutdown)
            try await backend.renameDevice(created.id, to: "TetherTest-Renamed")
            var renamed: DeviceDescriptor?
            for _ in 0..<20 {
                renamed = try await backend.devices().first { $0.id == created.id }
                if renamed?.name == "TetherTest-Renamed" { break }
                try await Task.sleep(for: .milliseconds(250))
            }
            #expect(renamed?.name == "TetherTest-Renamed")
        } catch {
            try? await backend.deleteDevice(created.id)
            throw error
        }
        try await backend.deleteDevice(created.id)
        #expect(try await !backend.devices().contains { $0.id == created.id })
    }

    // MARK: Display, settings and location

    @Test func displayReportsItsColourSpace() async throws {
        try await withSession { session in
            let display = try #require(session.display)
            // The simulator tags its framebuffer Display P3 but draws sRGB, which reads as sRGB.
            #expect(display.info.colorSpaceName == nil)
            let screenshot = try await session.screenshot()
            #expect(screenshot.pixelSize == display.info.pixelSize)
        }
    }

    @Test func settingsSupportSaysWhatCanChange() async throws {
        try await withSession { session in
            let support = await session.settingsSupport()
            #expect(support.isSupported(.appearance))
            #expect(support.isSupported(.contentSize))
            #expect(support.isSupported(.reduceMotion))
            #expect(support.isSupported(.simulatedLocation))
            #expect(support.reason(for: .voiceOver)?.isEmpty == false)
            await #expect(throws: DeviceError.self) { try await session.apply(.voiceOver(true)) }
        }
    }

    @Test func settingsReachTheApp() async throws {
        try await withSession { session in
            let original = try await session.settings()
            try await launchFixture(session)
            try await session.apply(.appearance(.dark))
            try await session.apply(.reduceMotion(true))
            _ = try await element(id: "settings", in: session) { text(of: $0).contains("style=dark") && text(of: $0).contains("motion=reduced") }
            try await session.apply(.appearance(original.appearance ?? .light))
            try await session.apply(.reduceMotion(original.reduceMotion ?? false))
            _ = try await element(id: "settings", in: session) { !text(of: $0).contains("motion=reduced") }
        }
    }

    /// Slow Animations is a Darwin notification state, so the proof is UIKit's own animation speed
    /// factor in the fixture app: 10 while on, 1 when off, changing while the app keeps running.
    @Test func slowAnimationsTurnOnAndOffAndTheRunningAppFollows() async throws {
        try await withSession { session in
            let support = await session.settingsSupport()
            #expect(support.isSupported(.slowAnimations))
            let original = try await session.settings().slowAnimations ?? false
            try await launchFixture(session)
            do {
                try await session.apply(.slowAnimations(false))
                #expect(try await session.settings().slowAnimations == false)
                _ = try await element(id: "settings", in: session) { text(of: $0).hasSuffix("drag=1") }

                try await session.apply(.slowAnimations(true))
                #expect(try await session.settings().slowAnimations == true)
                _ = try await element(id: "settings", in: session) { text(of: $0).hasSuffix("drag=10") }

                try await session.apply(.slowAnimations(false))
                #expect(try await session.settings().slowAnimations == false)
                _ = try await element(id: "settings", in: session) { text(of: $0).hasSuffix("drag=1") }
            } catch {
                try? await session.apply(.slowAnimations(original))
                throw error
            }
            try await session.apply(.slowAnimations(original))
        }
    }

    @Test func locationReachesTheAppAndAnotherProcess() async throws {
        try await withSession { session in
            try await ensureFixture(session)
            let udid = try #require(LiveSimulator.udid)
            _ = try await simctl(["privacy", udid, "grant", "location", FixtureApp.bundleID])
            try await session.setSimulatedLocation(GeoLocation(latitude: 10.5, longitude: 20.25))
            try await launchFixture(session)
            _ = try await element(id: "location", in: session, seconds: 20) { text(of: $0) == "location 10.5000,20.2500" }
            #expect(try await session.settings().simulatedLocation?.latitude == 10.5)

            // A fresh store reads what this one wrote, as a new process would.
            let fresh = SimulatedLocations(store: SimulatorBootState(directory: SimulatorBootState.defaultDirectory))
            #expect(session.bootTime != nil)
            #expect(fresh.location(for: udid, bootTime: session.bootTime)?.latitude == 10.5)
            let other = try await LiveSimulator.backend().openSimulatorSession(for: DeviceID(udid))
            #expect(try await other.settings().simulatedLocation?.longitude == 20.25)
            await other.invalidate()

            try await session.setSimulatedLocation(nil)
            #expect(fresh.location(for: udid, bootTime: session.bootTime) == nil)
        }
    }

    // MARK: Input

    @Test func pinchScalesWithTwoFingers() async throws {
        try await withSession { session in
            try await launchFixture(session)
            let area = try await element(id: "pinch-area", in: session)
            let centre = CGPoint(x: area.frame.midX, y: area.frame.midY)
            func fingers(_ spread: Double, _ phase: TouchPhase) -> [TouchPoint] {
                [TouchPoint(finger: 0, phase: phase, location: CGPoint(x: centre.x - spread / 2, y: centre.y)),
                 TouchPoint(finger: 1, phase: phase, location: CGPoint(x: centre.x + spread / 2, y: centre.y))]
            }
            try await session.sendTouches(fingers(60, .began))
            for step in 1...30 {
                try await Task.sleep(for: .milliseconds(16))
                try await session.sendTouches(fingers(60 + 140 * Double(step) / 30, .moved))
            }
            try await session.sendTouches(fingers(200, .ended))
            let label = try await element(id: "pinch-scale", in: session) { text(of: $0).hasSuffix("touches 2") }
            let scale = Double(text(of: label).split(separator: " ")[1]) ?? 0
            #expect(scale > 2, "\(text(of: label))")
        }
    }

    @Test func shakeReachesTheApp() async throws {
        try await withSession { session in
            try await launchFixture(session)
            try await session.perform(.shake)
            _ = try await element(id: "shake-count", in: session) { text(of: $0) == "shakes 1" }
        }
    }

    @Test func immediateReadsSeeTheNewTapCountAndWebContent() async throws {
        try await withSession { session in
            try await launchFixture(session)
            for count in 1...3 {
                let targets = try await session.uiTreeForTarget().flattened()
                let button = try #require(targets.first { $0.identifier == "tap-target" })
                try await session.tap(at: CGPoint(x: button.frame.midX, y: button.frame.midY))
                let observed = try await session.uiTree().flattened()
                let label = try #require(observed.first { $0.identifier == "tap-count" })
                #expect(text(of: label) == "taps \(count)")
            }

            let open = try await element(id: "open-web", in: session)
            try await session.tap(at: CGPoint(x: open.frame.midX, y: open.frame.midY))
            // WebKit starts a separate process. Wait only for the initial page load.
            let deadline = ContinuousClock.now + .seconds(20)
            while ContinuousClock.now < deadline {
                if try await session.uiTree().flattened().contains(where: { $0.label == "Web Button" }) { break }
                try await Task.sleep(for: .milliseconds(200))
            }
            let targets = try await session.uiTreeForTarget().flattened()
            #expect(targets.contains { $0.label == "Web Heading" })
            #expect(targets.contains { $0.label == "Paragraph from the web view." })
            let button = try #require(targets.first { $0.label == "Web Button" })
            try await session.tap(at: CGPoint(x: button.frame.midX, y: button.frame.midY))
            let updated = try await session.uiTree().flattened()
            #expect(updated.contains { $0.label == "Clicked" })
            #expect(!updated.contains { $0.label == "Web Button" })
        }
    }

    @Test func rotationTurnsTheAppAndTapsStillLand() async throws {
        try await withSession { session in
            try await launchFixture(session)
            var updates = session.orientationUpdates().makeAsyncIterator()
            #expect(await updates.next() == .portrait)
            let portraitFrame = try await element(id: "tap-target", in: session).frame
            try await session.setOrientation(.landscapeLeft)
            #expect(session.orientation == .landscapeLeft)
            #expect(await updates.next() == .landscapeLeft)
            // Frames stay in the display's native (portrait) space, so a tap at the reported
            // centre must land on the turned button. Its frame changes once the app has turned.
            let button = try await element(id: "tap-target", in: session) { $0.frame != portraitFrame }
            let before = text(of: try await element(id: "tap-count", in: session))
            try await session.tap(at: CGPoint(x: button.frame.midX, y: button.frame.midY))
            _ = try await element(id: "tap-count", in: session) { text(of: $0) != before }
            try await session.setOrientation(.portrait)
            #expect(session.orientation == .portrait)
        }
    }

    @Test func typesUSTextAndRefusesTheRest() async throws {
        try await withSession { session in
            try await launchFixture(session)
            let field = try await element(id: "field", in: session)
            try await session.tap(at: CGPoint(x: field.frame.midX, y: field.frame.midY))
            _ = try await element(id: "field", in: session) { $0.traits.contains("focused") }
            try await session.typeText("Tether 42!")
            _ = try await element(id: "field", in: session) { $0.value == "Tether 42!" }
            do {
                try await session.typeText("héllo")
                Issue.record("typing é should be refused")
            } catch DeviceError.unsupported(let reason) {
                #expect(reason.contains("pasteboard"))
            }
            _ = try await element(id: "field", in: session) { $0.value == "Tether 42!" }
            try await session.terminateApp(bundleID: FixtureApp.bundleID)
        }
    }
}
