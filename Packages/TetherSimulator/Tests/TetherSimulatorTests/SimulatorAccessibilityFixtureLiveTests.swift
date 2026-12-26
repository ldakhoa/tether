import CoreGraphics
import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

/// Installs the accessibility fixture on the booted simulator in `TETHER_SIM_UDID` and checks
/// that the simulator's accessibility tree shows its planted problems the way the audit expects
/// to read them. The audit itself runs in Tether's core and is tested there against the same
/// shapes.
///
/// The fixture is uninstalled afterwards, unless `TETHER_A11Y_KEEP_FIXTURE=1`: then it stays
/// open on the simulator, to look at by hand in the Accessibility tab or with
/// `tether call accessibility_audit`.
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct SimulatorAccessibilityFixtureLiveTests {
    private static let keepsFixture = ProcessInfo.processInfo.environment["TETHER_A11Y_KEEP_FIXTURE"] == "1"

    @Test func theFixtureShowsItsPlantedProblems() async throws {
        let directory = FileManager.default.temporaryDirectory.appending(
            path: "tether-a11y-live-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let app = try await AccessibilityFixtureApp.build(in: directory)

        let session = try await LiveSimulator.backend().openSimulatorSession(for: DeviceID(try #require(LiveSimulator.udid)))
        func remove() async {
            try? await session.terminateApp(bundleID: AccessibilityFixtureApp.bundleID)
            try? await session.uninstallApp(bundleID: AccessibilityFixtureApp.bundleID)
        }
        await remove()
        do {
            try await check(session, app: app)
        } catch {
            if !Self.keepsFixture { await remove() }
            await session.invalidate()
            throw error
        }
        if !Self.keepsFixture { await remove() }
        await session.invalidate()
    }

    private func check(_ session: SimulatorSession, app: URL) async throws {
        try await session.installApp(at: app)
        var options = AppLaunchOptions()
        options.terminateRunning = true
        try await session.launchApp(bundleID: AccessibilityFixtureApp.bundleID, options: options)

        // The tree appears once the first frame is drawn.
        var tree: UIElement?
        let deadline = ContinuousClock.now + .seconds(30)
        while ContinuousClock.now < deadline {
            if let read = try? await session.uiTree(), read.flattened().contains(where: { $0.label == AccessibilityFixtureApp.heading }) {
                tree = read
                break
            }
            try await Task.sleep(for: .milliseconds(300))
        }
        let elements = try #require(tree, "the fixture never showed its heading").flattened()

        let close = try #require(elements.first { $0.identifier == AccessibilityFixtureApp.closeIdentifier })
        #expect(close.role == "Button")
        #expect((close.label ?? "").isEmpty, "the close button has the label \(close.label ?? "")")
        let help = try #require(elements.first { $0.label == "Help" })
        #expect(help.frame.size == CGSize(width: 30, height: 30))
        #expect(elements.filter { $0.role == "Button" && $0.label == "Edit" }.count == 2)
        #expect(elements.contains { $0.label == AccessibilityFixtureApp.footnote })
    }
}
