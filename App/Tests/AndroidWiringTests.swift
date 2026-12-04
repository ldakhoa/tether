import Foundation
import Testing
import TetherAndroid
import TetherCore
import TetherPhysical
@testable import Tether

/// Android emulators in the sidebar: their own group, and no nagging on a Mac without the SDK.
struct AndroidWiringTests {
    private func emulator(_ name: String, _ state: DeviceState = .shutdown) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(name), name: name, kind: .emulator, platform: .android, osVersion: "10",
            modelName: "Pixel 3a", state: state, backendID: AndroidBackend.backendID
        )
    }

    @Test func emulatorsHaveTheirOwnGroup() {
        let sections = DeviceSection.sections(for: [
            emulator("TetherTest Android"),
            DeviceDescriptor(
                id: "phone", name: "Phone", kind: .physical, platform: .android, osVersion: "15",
                modelName: "Pixel 9", state: .booted, backendID: "other"
            ),
        ])
        #expect(sections.map(\.group) == [.devices, .emulators])
        #expect(DeviceGroup.emulators.title == "Android Emulators")
        #expect(DeviceGroup.emulators.singularTitle == "Android Emulator")
        #expect(DevicePlatform.android.symbolName == "smartphone")
    }

    @Test func androidFramesAreGeneric() {
        let family = DeviceShapeCatalog.family(for: emulator("Pixel"), screenSize: .init(width: 412, height: 915))
        #expect(family == .generic)
    }

    @Test func aMissingSDKIsNotShownAsAProblem() {
        // The registry reports backends by display name; the quiet list must match the backend's.
        #expect(BackendStatus.quietWhenUnavailable.contains(AndroidBackend().displayName))
        let missing = BackendStatus(
            name: AndroidBackend().displayName,
            availability: .unavailable(reason: "The Android SDK is not installed.", recovery: nil)
        )
        #expect(missing.isQuietWhenUnavailable)
        #expect(!BackendStatus(name: "Simulators", availability: .available).isQuietWhenUnavailable)
    }
}

/// The app's own backend set lists a running test emulator. Runs only inside
/// `Scripts/with-emulator.sh TetherTest-Android`, with the AVD passed through xcodebuild as
/// `TEST_RUNNER_TETHER_EMULATOR_AVD`; it looks, and starts or stops nothing.
@Suite(
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_EMULATOR_AVD"]?.hasPrefix("TetherTest-") == true,
        "runs inside Scripts/with-emulator.sh"))
struct AndroidLiveListingTests {
    @Test func liveBackendsListTheRunningEmulator() async throws {
        let avd = try #require(ProcessInfo.processInfo.environment["TETHER_EMULATOR_AVD"])
        let backends = liveBackends(physical: PhysicalDeviceBackend(options: PhysicalBackendOptions(driverPolicy: .never)))
        #expect(backends.contains { $0.id == AndroidBackend.backendID })
        let registry = DeviceRegistry(backends: backends)
        var listed: DeviceDescriptor?
        for _ in 0..<30 {
            listed = await registry.refresh().first { $0.backendID == AndroidBackend.backendID && $0.id.rawValue == avd }
            if listed?.state == .booted { break }
            try await Task.sleep(for: .seconds(1))
        }
        let device = try #require(listed)
        print("android-live: \(device.id.rawValue) · \(device.name) · \(device.kind) · \(device.platform) · Android \(device.osVersion) · \(device.state)")
        #expect(device.state == .booted)
        #expect(DeviceGroup(kind: device.kind) == .emulators)
        #expect(DeviceSection.sections(for: [device]).first?.group.title == "Android Emulators")
    }
}
