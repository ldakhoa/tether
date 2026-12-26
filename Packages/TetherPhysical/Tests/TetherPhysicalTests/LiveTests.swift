import Foundation
import TetherCore
import Testing

@testable import TetherPhysical

/// Runs against whatever devices this Mac sees, read-only: list, open a session, read the
/// display, settings and orientation, take one screenshot. Set `TETHER_PHYSICAL_LIVE=1` to run;
/// `TETHER_PHYSICAL_DEVICE=<identifier>` picks the device (the first usable one otherwise), and
/// `TETHER_PHYSICAL_SIMULATORS=1` lets it pick a booted simulator. Nothing is installed,
/// launched or changed.
@Suite("Live devices", .enabled(if: ProcessInfo.processInfo.environment["TETHER_PHYSICAL_LIVE"] == "1"), .serialized)
struct LiveTests {
    private let environment = ProcessInfo.processInfo.environment

    private func backend() -> PhysicalDeviceBackend {
        PhysicalDeviceBackend(
            options: PhysicalBackendOptions(
                includeSimulators: environment["TETHER_PHYSICAL_SIMULATORS"] == "1",
                driverPolicy: .never,
                mirror: .screenshots
            )
        )
    }

    private func pick(_ devices: [DeviceDescriptor]) throws -> DeviceDescriptor {
        if let wanted = environment["TETHER_PHYSICAL_DEVICE"] {
            return try #require(devices.first { $0.id.rawValue == wanted }, "No device \(wanted)")
        }
        return try #require(devices.first { $0.state == .booted }, "No usable device")
    }

    @Test func availability() async {
        #expect(await backend().availability() == .available)
    }

    @Test func physicalFoldableFrame() async throws {
        let backend = PhysicalDeviceBackend(options: PhysicalBackendOptions(driverPolicy: .never))
        let device = try pick(try await backend.devices())
        guard device.kind == .physical, device.modelIdentifier == "iPhone19,4" else { return }
        let session = try await backend.openSession(for: device.id)
        let display = try #require(session.display as? PollingDisplay)
        let consumer = Task { for await _ in display.frames() {} }
        defer { consumer.cancel() }
        let deadline = ContinuousClock.now + .seconds(12)
        while !(display.receivingVideo && display.latestFrame != nil), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
        }
        let frame = try #require(display.latestFrame)
        var updates = session.activeDisplayUpdates().makeAsyncIterator()
        let panel = try #require(await updates.next())
        #expect(panel.isCover != nil)
        #expect(abs(panel.info.pixelSize.width / panel.info.pixelSize.height - frame.pixelSize.width / frame.pixelSize.height) < 0.008)
        #expect(try await session.postureState().settable.isEmpty)
        print("\(panel.name): \(frame.surface.width)×\(frame.surface.height), \(session.orientation), \(display.framesPerSecond) fps, video: \(display.receivingVideo)")
        await session.invalidate()
    }

    @Test func readOnlySession() async throws {
        let backend = backend()
        let device = try pick(try await backend.devices())
        let session = try await backend.openSession(for: device.id)

        let info = try #require(session.display).info
        #expect(info.pixelSize.width > 0 && info.pixelSize.height > info.pixelSize.width)

        let screenshot = try await session.screenshot()
        #expect(screenshot.pixelSize.width > 0)

        if session.capabilities.contains(.settings) {
            _ = try await session.settings()
        }
        if session.capabilities.contains(.rotation) {
            _ = session.orientation
        }
        let apps = try await session.installedApps()
        #expect(!apps.isEmpty)

        // Settings' icon: present on every device, nothing personal.
        if let icon = try await session.appIcon(bundleID: "com.apple.Preferences") {
            #expect(icon.starts(with: [0x89, 0x50, 0x4E, 0x47]))
            print("App icon: \(icon.count) bytes")
        }
        let diagnostics = await session.diagnostics()
        print("Diagnostics: \(diagnostics.engine ?? "-") · \(diagnostics.mirror ?? "-") · \(diagnostics.quality ?? "-") · \(diagnostics.input ?? "-")")
        await session.invalidate()
    }
}
