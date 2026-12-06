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

    @Test func androidDevicesGetNativeAndroidFrames() {
        let phone = DeviceShapeCatalog.family(for: emulator("Pixel"), screenSize: .init(width: 412, height: 915))
        #expect(phone == .androidPhone)
        let fold = DeviceDescriptor(
            id: "fold", name: "Pixel 9 Pro Fold", kind: .emulator, platform: .android, osVersion: "15",
            modelName: "Pixel 9 Pro Fold", modelIdentifier: "pixel_9_pro_fold", state: .booted,
            backendID: AndroidBackend.backendID, formFactor: .foldable
        )
        #expect(DeviceShapeCatalog.family(for: fold, screenSize: .init(width: 411, height: 923)) == .androidFoldableCover)
        #expect(DeviceShapeCatalog.family(for: fold, screenSize: .init(width: 791, height: 820)) == .androidFoldableInner)
    }

    @Test func aMissingSDKIsNotShownAsAProblem() {
        // The registry reports backends by display name; the quiet list must match both Android backends.
        #expect(BackendStatus.quietWhenUnavailable.contains(AndroidBackend().displayName))
        #expect(BackendStatus.quietWhenUnavailable.contains(AndroidPhysicalBackend().displayName))
        let missing = BackendStatus(
            name: AndroidBackend().displayName,
            availability: .unavailable(reason: "The Android SDK is not installed.", recovery: nil)
        )
        #expect(missing.isQuietWhenUnavailable)
        let missingPhysical = BackendStatus(
            name: AndroidPhysicalBackend().displayName,
            availability: .unavailable(reason: "Android platform-tools (adb) is not installed.", recovery: nil)
        )
        #expect(missingPhysical.isQuietWhenUnavailable)
        #expect(!BackendStatus(name: "Simulators", availability: .available).isQuietWhenUnavailable)
    }

    @Test func androidUnavailableAdviceExplainsUSBDebuggingAndOffline() {
        let unauth = DeviceDescriptor(
            id: "USB1", name: "Pixel 9", kind: .physical, platform: .android, osVersion: "15",
            modelName: "Pixel 9", state: .unavailable, backendID: AndroidPhysicalBackend.backendID,
            unavailabilityReason: "USB debugging is not authorized: unlock the device and tap Allow."
        )
        #expect(UnavailabilityAdvice.advice(for: unauth).contains("Allow USB debugging"))

        let offline = DeviceDescriptor(
            id: "WIFI1", name: "Pixel 9", kind: .physical, platform: .android, osVersion: "15",
            modelName: "Pixel 9", state: .unavailable, backendID: AndroidPhysicalBackend.backendID,
            unavailabilityReason: "The device is offline."
        )
        #expect(UnavailabilityAdvice.advice(for: offline).lowercased().contains("usb"))
    }

    @Test func androidInfoTextUsesDPDensityFormFactorAndNativeIDLabels() {
        let emu = emulator("Pixel_9_Pro_Fold_API_35", .booted)
        var fold = emu
        fold.modelName = "Pixel 9 Pro Fold"
        fold.formFactor = .foldable
        var flip = emu
        flip.modelName = "Galaxy Z Flip 6"
        flip.formFactor = .flip
        var tablet = emu
        tablet.modelName = "Pixel Tablet"
        tablet.formFactor = .tablet
        let physical = DeviceDescriptor(
            id: "R5CT123456A", name: "Pixel 9", kind: .physical, platform: .android, osVersion: "15",
            modelName: "Pixel 9", state: .booted, backendID: AndroidPhysicalBackend.backendID
        )
        let ios = DeviceDescriptor(
            id: "IOS-UUID", name: "iPhone 17", kind: .simulator, platform: .iOS, osVersion: "26.3",
            modelName: "iPhone 17", state: .booted, backendID: "simctl"
        )

        #expect(DeviceInfoText.identifierLabel(for: emu) == "AVD Name")
        #expect(DeviceInfoText.identifierLabel(for: physical) == "ADB Serial")
        #expect(DeviceInfoText.identifierLabel(for: ios) == "UDID")

        #expect(DeviceInfoText.formFactor(for: emu) == "Phone")
        #expect(DeviceInfoText.formFactor(for: fold) == "Foldable")
        #expect(DeviceInfoText.formFactor(for: flip) == "Flip")
        #expect(DeviceInfoText.formFactor(for: tablet) == "Tablet")
        #expect(DeviceInfoText.formFactor(for: ios) == nil)

        #expect(DeviceInfoText.activeDisplay(name: "Inner", hingeAngle: 180) == "Inner · 180°")
        #expect(DeviceInfoText.activeDisplay(name: "Cover", hingeAngle: nil) == "Cover")
        #expect(DeviceInfoText.activeDisplay(name: nil, hingeAngle: 90) == nil)

        let info = DisplayInfo(pixelSize: CGSize(width: 1080, height: 2400), scale: 2.625)
        let androidScreen = DeviceInfoText.screen(info, platform: .android)?.replacingOccurrences(of: "\u{00A0}", with: " ")
        #expect(androidScreen == "411 × 914 dp, 1080 × 2400 px, 420 dpi")
        let iosScreen = DeviceInfoText.screen(info, platform: .iOS)?.replacingOccurrences(of: "\u{00A0}", with: " ")
        #expect(iosScreen == "411 × 914 pt, 1080 × 2400 px, @2.625x")
    }

    @Test func postureSymbolsAdaptToHorizontalFlipAxis() {
        #expect(PostureBarState.symbol(.closed, foldAxis: .vertical) == "rectangle.portrait")
        #expect(PostureBarState.symbol(.halfOpen, foldAxis: .vertical) == "book")
        #expect(PostureBarState.symbol(.open, foldAxis: .vertical) == "rectangle.split.2x1")

        #expect(PostureBarState.symbol(.closed, foldAxis: .horizontal) == "square")
        #expect(PostureBarState.symbol(.halfOpen, foldAxis: .horizontal) == "rectangle.split.1x2")
        #expect(PostureBarState.symbol(.open, foldAxis: .horizontal) == "rectangle.portrait")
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
