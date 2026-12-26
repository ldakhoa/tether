import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

/// Tests against real CoreSimulator. They run only with `TETHER_SIM_TESTS=1`; the ones that read or
/// drive a device also need `TETHER_SIM_UDID` naming a booted simulator, so they never pick one
/// that someone is using.
enum LiveSimulator {
    static let enabled = ProcessInfo.processInfo.environment["TETHER_SIM_TESTS"] == "1"
    static let udid = ProcessInfo.processInfo.environment["TETHER_SIM_UDID"].flatMap { $0.isEmpty ? nil : $0 }
    /// Set when the simulator is in a sandbox that `tether-sim --sandbox=<ports>` booted it in,
    /// with the same list of ports, which may be empty.
    static let sandbox = ProcessInfo.processInfo.environment["TETHER_SIM_SANDBOX_PORTS"].map { text in
        SimulatorSandbox(
            ports: text.isEmpty ? [] : SimulatorSandbox.ports(from: text) ?? [],
            directory: Tether.applicationSupportDirectory.appending(path: "SimulatorSandbox", directoryHint: .isDirectory))
    }

    static func backend() -> SimulatorBackend { SimulatorBackend(sandbox: sandbox) }
}

@Suite(.enabled(if: LiveSimulator.enabled, "set TETHER_SIM_TESTS=1 to run against real simulators"))
struct SimulatorBackendLiveTests {
    @Test func backendIsAvailable() async {
        let availability = await SimulatorBackend().availability()
        #expect(availability == .available, "\(availability)")
    }

    @Test func listsSimulatorsWithCompleteDescriptors() async throws {
        let devices = try await SimulatorBackend().devices()
        #expect(!devices.isEmpty)
        for device in devices {
            #expect(device.kind == .simulator)
            #expect(device.backendID == "simulator")
            #expect(!device.osVersion.isEmpty)
            #expect(!device.modelName.isEmpty)
        }
    }

    @Test func deviceChangesStartsWithTheCurrentList() async throws {
        let backend = SimulatorBackend()
        let expected = Set(try await backend.devices().map(\.id))
        var iterator = backend.deviceChanges().makeAsyncIterator()
        let first = await iterator.next()
        #expect(first.map { Set($0.map(\.id)) } == expected)
    }
}

@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct SimulatorSessionLiveTests {
    func withSession(_ body: (SimulatorSession) async throws -> Void) async throws {
        let backend = LiveSimulator.backend()
        let id = DeviceID(try #require(LiveSimulator.udid))
        let session = try await backend.openSimulatorSession(for: id)
        do {
            try await body(session)
        } catch {
            await session.invalidate()
            throw error
        }
        await session.invalidate()
    }

    @Test func framebufferHasTheDeviceResolution() async throws {
        try await withSession { session in
            let display = try #require(session.display)
            #expect(display.info.pixelSize.width > 0)
            #expect(display.info.scale >= 1)
            let screenshot = try await session.screenshot()
            #expect(screenshot.pixelSize == display.info.pixelSize)
        }
    }

    @Test func uiTreeHasLabelledElementsInPoints() async throws {
        try await withSession { session in
            let tree = try await session.uiTree()
            let elements = tree.flattened()
            #expect(elements.contains { $0.label != nil })
            #expect(elements.allSatisfy { !$0.role.hasPrefix("AX") })
            let size = try #require(session.display).info.pointSize
            #expect(tree.frame.width <= size.width + 1)
        }
    }

    @Test func tappingGeneralInSettingsOpensIt() async throws {
        try await withSession { session in
            _ = try await session.launchApp(bundleID: "com.apple.Preferences", options: AppLaunchOptions(terminateRunning: true))
            let general = try await waitForElement(labelled: "General", in: session)
            try await session.tap(at: CGPoint(x: general.frame.midX, y: general.frame.midY))
            // The General screen has "About"; the root list does not.
            _ = try await waitForElement(labelled: "About", in: session)
            try await session.pressButton(.home)
        }
    }

    @Test func installedAppsIncludeSettings() async throws {
        try await withSession { session in
            let apps = try await session.installedApps()
            #expect(apps.contains { $0.bundleID == "com.apple.Preferences" && $0.isSystemApp })
        }
    }

    // Open Settings on the iPhone Duo's inner screen before running this targeted regression.
    @Test(.enabled(if: ProcessInfo.processInfo.environment["TETHER_SIM_HOME_GESTURE_TEST"] == "1"))
    func bottomEdgeSwipeGoesHomeOnDuoInnerScreen() async throws {
        try await withSession { session in
            let display = try #require(session.display as? SimulatorDisplay)
            try #require(display.screenName == SimulatorSession.innerScreenName)
            try #require(try await session.foregroundApp()?.bundleID == "com.apple.Preferences")

            let size = display.info.pointSize
            let orientation = try await session.refreshOrientation()
            let uprightSize = orientation.uprightSize(for: size)
            let start = CGPoint(x: uprightSize.width / 2, y: uprightSize.height - 0.5)
            let end = CGPoint(x: start.x, y: uprightSize.height / 2)
            try await session.swipe(
                from: orientation.nativePoint(for: start, in: size),
                to: orientation.nativePoint(for: end, in: size),
                duration: .milliseconds(250)
            )

            // SpringBoard isn't a UIKitApplication job. Look for its Home Screen search button.
            for _ in 0..<5 {
                try await Task.sleep(for: .milliseconds(300))
                let tree = try await session.uiTree()
                if tree.flattened().contains(where: { $0.identifier == "spotlight-search-button" }) { return }
            }
            Issue.record("The swipe did not open the Home Screen.")
        }
    }

    // Another tool's quick taps on the simulator are dropped while Tether holds the dtuhidd
    // connection, so it is closed once input is idle and opened again by the next send.
    @Test func inputConnectionClosesWhenIdleAndOpensAgainForTheNextTap() async throws {
        try await withSession { session in
            let hid = try #require(session.hid)
            guard hid.transportName == "dtuhid" else { return }
            #expect(await isReleased(hid), "Opening a session kept the input connection.")

            _ = try await session.launchApp(bundleID: "com.apple.Preferences", options: AppLaunchOptions(terminateRunning: true))
            let general = try await waitForElement(labelled: "General", in: session)
            try await session.tap(at: CGPoint(x: general.frame.midX, y: general.frame.midY))
            // The tap that opened the connection again landed.
            _ = try await waitForElement(labelled: "About", in: session)
            #expect(await isReleased(hid), "The input connection stayed open after the tap.")

            // A key held down keeps the connection past the idle interval; lifting it lets it go.
            hid.idleReleaseInterval = 0.2
            try await send { hid.sendKeyUsage(0xE1, down: true, completion: $0) }  // Left Shift
            try await Task.sleep(for: .seconds(hid.idleReleaseInterval * 2))
            #expect(hid.holdsInputConnection, "The input connection closed while a key was down.")
            try await send { hid.sendKeyUsage(0xE1, down: false, completion: $0) }
            #expect(await isReleased(hid), "The input connection stayed open after the key was lifted.")
            try await session.pressButton(.home)
        }
    }

    // The Accessibility page of Settings rebuilds its list when a pointing device comes or goes, and
    // an iOS 27 guest gets one with every input connection. A finger already down loses its touch.
    @Test(arguments: [false, true])
    func theFirstTouchAfterAPauseReachesAPageThatRebuildsForANewDevice(live: Bool) async throws {
        try await withSession { session in
            let hid = try #require(session.hid)
            guard hid.transportName == "dtuhid" else { return }
            _ = try await session.launchApp(bundleID: "com.apple.Preferences", options: AppLaunchOptions(terminateRunning: true))
            let accessibility = try await waitForElement(labelled: "Accessibility", in: session)
            try await session.tap(at: CGPoint(x: accessibility.frame.midX, y: accessibility.frame.midY))
            let motion = try await waitForElement(labelled: "Motion", in: session)
            #expect(await isReleased(hid), "The input connection stayed open after the tap.")

            let point = CGPoint(x: motion.frame.midX, y: motion.frame.midY)
            if live {
                try await session.sendLiveTouches([TouchPoint(phase: .began, location: point)])
                try await Task.sleep(for: .milliseconds(60))  // real-time: how long a person's finger stays down
                try await session.sendLiveTouches([TouchPoint(phase: .ended, location: point)])
            } else {
                try await session.tap(at: point)
            }
            _ = try await waitForElement(labelled: "Reduce Motion", in: session)
            try await session.pressButton(.home)
        }
    }

    func send(_ body: (@escaping @Sendable (Error?) -> Void) -> Void) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            body { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
    }

    func isReleased(_ hid: TSBHIDClient) async -> Bool {
        for _ in 0..<20 {
            if !hid.holdsInputConnection { return true }
            try? await Task.sleep(for: .milliseconds(250))
        }
        return false
    }

    /// The accessibility tree trails the screen by a second or two after a transition, and a list
    /// that has just appeared can still move its rows: Settings adds a row above "General" a
    /// moment after it opens. So the element is returned once two reads in a row find it in the
    /// same place, which is where a tap will find it too.
    func waitForElement(labelled label: String, in session: SimulatorSession) async throws -> UIElement {
        var previous: UIElement?
        var timeouts = 0
        for _ in 0..<30 {
            let tree: UIElement
            do {
                tree = try await session.uiTree()
            } catch DeviceError.timedOut where timeouts < 2 {
                // Settings can stop answering accessibility queries while it loads on first boot.
                // Require two fresh, stable reads after a timeout. Never repeat the tap.
                timeouts += 1
                previous = nil
                try await Task.sleep(for: .milliseconds(500))
                continue
            }
            let element = tree.flattened().first { $0.label == label && $0.frame.height > 0 }
            if let element, element.frame == previous?.frame { return element }
            previous = element
            try await Task.sleep(for: .milliseconds(500))
        }
        Issue.record("No element labelled \"\(label)\" appeared.")
        throw DeviceError.timedOut("finding \(label)")
    }
}
