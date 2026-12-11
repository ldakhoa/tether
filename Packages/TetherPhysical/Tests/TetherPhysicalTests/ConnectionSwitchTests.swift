import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import Testing

@testable import TetherPhysical

/// A real device moving between Wi-Fi and USB, through a fake `devicectl` and a fake live
/// stream: nothing here starts a process, opens a capture session or touches a device.
@Suite("Following the cable")
struct ConnectionSwitchTests {
    /// Answers `devicectl` from fixtures, with the phone listed on whichever transport the test
    /// sets, and counts the listings.
    final class FakeDeviceCtl: Sendable {
        private let transport: Mutex<String>
        private let listings = Mutex(0)

        init(transport: String) {
            self.transport = Mutex(transport)
        }

        var listCount: Int { listings.withLock { $0 } }
        func setTransport(_ value: String) { transport.withLock { $0 = value } }

        var runner: DeviceCtl.Runner {
            { [self] _, arguments, _, _ in
                guard arguments.first == "devicectl", let flag = arguments.firstIndex(of: "--json-output") else {
                    return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
                }
                let command = Array(arguments[1..<flag])
                let body: Data
                if command.starts(with: ["list", "devices"]) {
                    listings.withLock { $0 += 1 }
                    body = try Self.listing(transport: transport.withLock { $0 })
                } else if command.starts(with: ["device", "info", "lockState"]) {
                    body = try Fixture.data("lockState")
                } else if command.starts(with: ["device", "info", "displays"]) {
                    body = try Fixture.data("displays")
                } else {
                    body = Data(#"{"info":{"jsonVersion":5,"outcome":"success"},"result":{}}"#.utf8)
                }
                try body.write(to: URL(fileURLWithPath: arguments[flag + 1]))
                return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
            }
        }

        /// The fixture's phone alone, connected over `transport` ("wired" or "localNetwork"),
        /// with the features of a connected phone that takes screenshots.
        static func listing(transport: String) throws -> Data {
            let data = try Fixture.data("list-devices")
            var root = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            var result = try #require(root["result"] as? [String: Any])
            let devices = try #require(result["devices"] as? [[String: Any]])
            var phone = try #require(devices.first { $0["identifier"] as? String == Fixture.phoneID })
            var connection = phone["connectionProperties"] as? [String: Any] ?? [:]
            connection["transportType"] = transport
            connection["tunnelState"] = "connected"
            phone["connectionProperties"] = connection
            if var properties = phone["properties"] as? [String: Any], var inner = properties["connection"] as? [String: Any] {
                inner["transportType"] = transport
                inner["state"] = "connected"
                properties["connection"] = inner
                phone["properties"] = properties
            }
            phone["capabilities"] = [
                ["featureIdentifier": "com.apple.coredevice.feature.capturescreenshot", "name": "Capture Screenshot"]
            ]
            result["devices"] = [phone]
            root["result"] = result
            return try JSONSerialization.data(withJSONObject: root)
        }
    }

    /// Stands in for the USB screen-capture stream.
    final class FakeCapture: DeviceDisplay, Sendable {
        let info = DisplayInfo(pixelSize: CGSize(width: 1320, height: 2868), scale: 3)
        var latestFrame: DisplayFrame? { nil }
        func frames() -> AsyncStream<DisplayFrame> { AsyncStream { _ in } }
    }

    /// Opens a `FakeCapture` while the test allows it, and counts the attempts.
    final class FakeCaptureSource: Sendable {
        private let available: Mutex<Bool>
        private let attempts = Mutex(0)

        init(available: Bool = true) { self.available = Mutex(available) }

        var openCount: Int { attempts.withLock { $0 } }

        var opener: PhysicalDeviceSession.CaptureOpener {
            { [self] record, _ in
                attempts.withLock { $0 += 1 }
                guard record.descriptor.connection == .usb, available.withLock({ $0 }) else { return nil }
                return FakeCapture()
            }
        }
    }

    private static let fastTiming = PhysicalDeviceBackend.WatchTiming(
        firstListingDelay: .milliseconds(10), settleInterval: .milliseconds(30), settleWindow: .milliseconds(600), tick: .milliseconds(10)
    )

    private func backend(_ deviceCtl: FakeDeviceCtl, capture: FakeCaptureSource, pollInterval: Duration = .seconds(3600)) -> PhysicalDeviceBackend {
        PhysicalDeviceBackend(
            options: PhysicalBackendOptions(pollInterval: pollInterval),
            deviceCtl: DeviceCtl(runner: deviceCtl.runner),
            timing: Self.fastTiming,
            captureOpener: capture.opener
        )
    }

    private static let phone = DeviceID(Fixture.phoneID)

    // MARK: The list after a USB notification

    @Test func aUSBNotificationKeepsListingUntilTheTransportChanges() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        let first = try #require(await iterator.next())
        #expect(first.first?.connection == .wifi)

        // CoreDevice still lists the phone on Wi-Fi for a while after the cable goes in.
        backend.requestRefresh()
        try await Task.sleep(for: .milliseconds(250))
        #expect(deviceCtl.listCount >= 3)
        deviceCtl.setTransport("wired")

        let next = try #require(await iterator.next())
        #expect(next.first?.connection == .usb)
    }

    @Test func listingStopsOnceTheListHasSettled() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        _ = await iterator.next()

        deviceCtl.setTransport("wired")
        backend.requestRefresh()
        _ = await iterator.next()
        // One more listing finds the same list, and then the 30-second rhythm (here an hour) resumes.
        try await Task.sleep(for: .milliseconds(200))
        let settled = deviceCtl.listCount
        try await Task.sleep(for: .milliseconds(200))
        #expect(deviceCtl.listCount == settled)
    }

    @Test func listingStopsWhenNothingChangesWithinTheWindow() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        _ = await iterator.next()

        backend.requestRefresh()
        try await Task.sleep(for: .milliseconds(900))
        let afterWindow = deviceCtl.listCount
        #expect(afterWindow > 3)
        try await Task.sleep(for: .milliseconds(200))
        #expect(deviceCtl.listCount == afterWindow)
    }

    @Test func settlingNeedsAChangeThenAStillList() {
        let start = PhysicalDeviceBackend.Settling(until: .now + .seconds(15))
        #expect(start.after(listingChanged: false) == start)
        let changed = start.after(listingChanged: true)
        #expect(changed?.changed == true)
        #expect(changed?.after(listingChanged: true) == changed)
        #expect(changed?.after(listingChanged: false) == nil)
    }

    // MARK: An open session

    @Test func aSessionOpenedOnWiFiMovesToTheLiveStreamWhenPluggedIn() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let capture = FakeCaptureSource()
        let backend = backend(deviceCtl, capture: capture)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        #expect(session.display is PollingDisplay)
        #expect(session.mirrorDescription == "Screenshots")
        #expect(session.device.connection == .wifi)
        #expect(capture.openCount == 0)

        var updates = session.activeDisplayUpdates().makeAsyncIterator()
        let before = try #require(await updates.next())

        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()

        #expect(session.display is FakeCapture)
        #expect(session.mirrorDescription == "Screen capture · USB")
        #expect(session.device.connection == .usb)
        #expect(await session.diagnostics().engine == "devicectl · USB")
        let after = try #require(await updates.next())
        #expect(after.id != before.id)
        #expect(after.name == "Screen capture")
        #expect(session.capabilities.contains(.display))
    }

    @Test func pullingTheCableGoesBackToScreenshots() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        #expect(session.display is FakeCapture)

        deviceCtl.setTransport("localNetwork")
        _ = try await backend.devices()
        await session.followingFinished()

        #expect(session.display is PollingDisplay)
        #expect(session.mirrorDescription == "Screenshots")
        #expect(session.device.connection == .wifi)
    }

    @Test func withoutTheLiveStreamTheSessionKeepsScreenshots() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let capture = FakeCaptureSource(available: false)
        let backend = backend(deviceCtl, capture: capture)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let polling = try #require(session.display as? PollingDisplay)

        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()

        #expect(capture.openCount == 1)
        #expect(session.display === polling)
        #expect(session.device.connection == .usb)
        // Listing again on the same transport does not try again.
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(capture.openCount == 1)
    }

    @Test func theWatchLoopMovesAnOpenSessionAfterAUSBNotification() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        _ = await iterator.next()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        var updates = session.activeDisplayUpdates().makeAsyncIterator()
        _ = await updates.next()

        backend.requestRefresh()
        try await Task.sleep(for: .milliseconds(60))
        deviceCtl.setTransport("wired")

        let moved = try #require(await updates.next())
        #expect(moved.name == "Screen capture")
        #expect(session.display is FakeCapture)
    }

    @Test func anInvalidatedSessionStopsFollowing() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let capture = FakeCaptureSource()
        let backend = backend(deviceCtl, capture: capture)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        await session.invalidate()

        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(capture.openCount == 0)
        #expect(session.display is PollingDisplay)
    }
}
