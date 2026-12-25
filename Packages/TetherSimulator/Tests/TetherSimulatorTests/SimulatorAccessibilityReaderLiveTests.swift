import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

/// Reads the accessibility fixture on the booted simulator in `TETHER_SIM_UDID` through the reader
/// inside the simulator, and checks that nothing but the speed depends on it.
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct SimulatorAccessibilityReaderLiveTests {
    @Test func readsTheSameScreenAsCoreSimulator() async throws {
        try await withFixture { session in
            session.useAccessibilityReader(true)
            let through = try await session.uiTree()
            session.useAccessibilityReader(false)
            let without = try await session.uiTree()
            #expect(lines(through).difference(from: lines(without)).isEmpty)
            #expect(through.flattened().contains { $0.identifier == AccessibilityFixtureApp.closeIdentifier })
        }
    }

    @Test func hitTestsTheSameElementAsCoreSimulator() async throws {
        try await withFixture { session in
            let help = try #require(try await session.uiTree().flattened().first { $0.label == "Help" })
            let center = CGPoint(x: help.frame.midX, y: help.frame.midY)
            session.useAccessibilityReader(true)
            let through = try await session.accessibilityHitTest(at: center)
            session.useAccessibilityReader(false)
            let without = try await session.accessibilityHitTest(at: center)
            #expect(through?.label == "Help")
            #expect(through?.frame == without?.frame)
        }
    }

    /// The program can end at any moment, also between the start of a read and its first answer.
    @Test func aReadWhoseReaderEndedStillFindsTheScreen() async throws {
        try await withFixture { session in
            let shared = try #require(SimulatorAccessibilityReader.shared(simctl: session.simctl, udid: session.device.id.rawValue))
            let connection = try #require(shared.connection())
            shared.stop()
            let bridgeDevice = session.bridgeDevice
            let labels: [String] = try await awaitBridge(timeout: .seconds(12), operation: "the accessibility tree") { resume in
                TSBAccessibility.readTree(
                    of: bridgeDevice, reader: connection, displayID: 0, timeout: 8, maxElements: 3000, maxDepth: 60, sampleSize: .zero,
                    nativePoint: nil, samplingPlan: nil, recheck: false, observedVersion: 0
                ) { root, _, _, error in
                    func labels(_ node: TSBAXNode) -> [String] { [node.label].compactMap(\.self) + node.children.flatMap(labels) }
                    if let root { resume(.success(labels(root))) } else { resume(.failure(error ?? DeviceError.operationFailed("No application."))) }
                }
            }
            #expect(labels.contains(AccessibilityFixtureApp.heading))
            #expect(await session.startAccessibilityReader(), "the next read starts the reader again")
        }
    }

    private func lines(_ tree: UIElement, _ depth: Int = 0) -> [String] {
        var alone = tree
        alone.children = []
        return ["\(depth) \(alone)"] + tree.children.flatMap { lines($0, depth + 1) }
    }

    /// Runs `body` with the fixture in front and the reader running.
    private func withFixture(_ body: (SimulatorSession) async throws -> Void) async throws {
        let directory = FileManager.default.temporaryDirectory.appending(
            path: "tether-reader-live-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let app = try await AccessibilityFixtureApp.build(in: directory)
        let session = try await LiveSimulator.backend().openSimulatorSession(for: DeviceID(try #require(LiveSimulator.udid)))
        let result: Result<Void, any Error>
        do {
            try await session.installApp(at: app)
            var options = AppLaunchOptions()
            options.terminateRunning = true
            try await session.launchApp(bundleID: AccessibilityFixtureApp.bundleID, options: options)
            try #require(await session.startAccessibilityReader())
            let deadline = ContinuousClock.now + .seconds(30)
            while try await !session.uiTree().flattened().contains(where: { $0.label == AccessibilityFixtureApp.heading }) {
                try #require(ContinuousClock.now < deadline, "the fixture never showed its heading")
                try await Task.sleep(for: .milliseconds(300))
            }
            try await body(session)
            result = .success(())
        } catch {
            result = .failure(error)
        }
        try? await session.terminateApp(bundleID: AccessibilityFixtureApp.bundleID)
        try? await session.uninstallApp(bundleID: AccessibilityFixtureApp.bundleID)
        await session.invalidate()
        try result.get()
    }
}
