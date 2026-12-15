import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct AndroidInspectorPanelTests {
    private func makeAndroidSession(
        kind: DeviceKind = .emulator,
        appActions: AppActionKinds = [.permissions, .statusBar]
    ) -> FakeSession {
        let device = DeviceDescriptor(
            id: kind == .emulator ? "Pixel_9_Pro_Fold_API_35" : "R5CT123456A",
            name: kind == .emulator ? "Pixel 9 Pro Fold" : "Pixel 9",
            kind: kind,
            platform: .android,
            osVersion: "15",
            modelName: kind == .emulator ? "Pixel 9 Pro Fold" : "Pixel 9",
            state: .booted,
            backendID: "android",
            formFactor: kind == .emulator ? .foldable : .phone
        )
        let session = FakeSession(device: device)
        session.setAppActions(appActions)
        return session
    }

    // MARK: Device Settings

    @Test func deviceSettingsShowsOnlyAndroidControlsWithAndroidNames() async {
        let emulatorSession = makeAndroidSession(kind: .emulator)
        let model = DeviceSettingsModel(session: emulatorSession)
        #expect(model.isAndroid)
        #expect(model.visibleDisplayFields == [
            .appearance, .colorFilter, .contentSize, .reduceMotion, .increaseContrast, .slowAnimations,
        ])
        #expect(!model.visibleDisplayFields.contains(.liquidGlass))
        #expect(!model.visibleDisplayFields.contains(.showBorders))
        #expect(!model.visibleDisplayFields.contains(.reduceTransparency))
        #expect(!model.visibleDisplayFields.contains(.voiceOver))
        #expect(!model.showsAudioRoutes)
        #expect(model.showsLocationCard)

        #expect(model.title(for: .appearance) == "Theme")
        #expect(model.title(for: .colorFilter) == "Color Correction")
        #expect(model.title(for: .contentSize) == "Font Size")
        #expect(model.title(for: .reduceMotion) == "Remove Animations")
        #expect(model.title(for: .increaseContrast) == "High Contrast Text")
        #expect(model.title(for: .volume) == "Media Volume")
        #expect(ContentSize.large.title(for: .android) == "100% (Default)")
        #expect(ContentSize.extraSmall.title(for: .android) == "80%")
        #expect(ContentSize.accessibilityExtraExtraExtraLarge.title(for: .android) == "250%")
        #expect(ContentSize.large.title(for: .iOS) == "Large (Default)")

        let physicalSession = ScriptedSession(
            base: makeAndroidSession(kind: .physical),
            capabilities: [.display, .touch, .settings]
        )
        let physicalModel = DeviceSettingsModel(session: physicalSession)
        #expect(!physicalModel.supportsLocation)
        #expect(!physicalModel.showsLocationCard)

        // Any setting not reported by the device (e.g. Android API 29 without dark mode / volume)
        // is omitted from availableDisplayFields and availableSoundFields instead of showing "Unavailable".
        let partialSession = ScriptedSession(base: makeAndroidSession(kind: .emulator))
        partialSession.hideSettings([.appearance, .volume, .colorFilter, .reduceMotion, .increaseContrast, .slowAnimations])
        let partialModel = DeviceSettingsModel(session: partialSession)
        await partialModel.refresh()
        #expect(partialModel.availableDisplayFields == [.contentSize])
        #expect(partialModel.availableSoundFields.isEmpty)
        #expect(partialModel.hasAvailableControls)

        // Also omits unavailable fields on Apple platforms (e.g. older iOS without Liquid Glass / VoiceOver).
        let iosPartial = ScriptedSession(
            base: makeFakeSession(),
            capabilities: [.display, .settings]
        )
        iosPartial.hideSettings([.liquidGlass, .showBorders, .reduceTransparency, .voiceOver, .audioOutput, .audioInput, .volume])
        let iosModel = DeviceSettingsModel(session: iosPartial)
        await iosModel.refresh()
        #expect(!iosModel.availableDisplayFields.contains(.liquidGlass))
        #expect(!iosModel.availableDisplayFields.contains(.voiceOver))
        #expect(iosModel.availableSoundFields.isEmpty)
        #expect(!iosModel.showsLocationCard)
    }

    // MARK: Apps

    @Test func appsFiltersSystemAppsAndAcceptsOnlyAPKsOnAndroid() async {
        let session = makeAndroidSession()
        session.setApps([
            AppInfo(bundleID: "com.example.shop", name: "Shop", version: "12", isDeveloperApp: true),
            AppInfo(bundleID: "com.android.settings", name: "Settings", version: "35", isSystemApp: true),
            AppInfo(bundleID: "com.google.android.gms", name: "Google Play services", version: "240", isSystemApp: true),
        ])
        let model = AppsModel(session: session)
        await model.refresh()

        #expect(AppsModel.Filter.allCases.map { $0.title(for: .android) } == ["All", "Installed", "Removable", "System"])
        model.filter = .apple
        #expect(model.visibleApps.map(\.bundleID) == ["com.google.android.gms", "com.android.settings"])
        model.filter = .developer
        #expect(model.visibleApps.map(\.bundleID) == ["com.example.shop"])

        #expect(model.allowedInstallExtensions == ["apk"])
        #expect(model.isInstallable(URL(filePath: "/tmp/app-debug.apk")))
        #expect(!model.isInstallable(URL(filePath: "/tmp/app.ipa")))
        let installedIPA = await model.install(from: URL(filePath: "/tmp/app.ipa"))
        #expect(!installedIPA)
        #expect(model.installState == .failed("app.ipa isn’t an app. Choose an .apk file."))
    }

    // MARK: App Actions

    @Test func appActionsHidesAppleOnlyCardsAndTailorsAndroidPermissionsAndRelaunch() async {
        let base = makeAndroidSession()
        base.setApps([
            AppInfo(bundleID: "com.example.shop", name: "Shop", isDeveloperApp: true),
        ])
        let session = FakeAppActionsSession(base: base, appActions: [.permissions, .statusBar])
        let model = AppActionsModel(session: session, store: InMemoryAppActionsStore())
        model.now = { Date(timeIntervalSince1970: 0) }
        await model.refresh()

        #expect(model.isAndroid)
        #expect(model.showsTargetAppCard)
        #expect(model.showsDeepLinkCard)
        #expect(model.showsPermissionsCard)
        #expect(model.showsStatusBarCard)
        #expect(model.showsRelaunchCard)
        #expect(!model.showsPushCard)
        #expect(!model.showsCameraCard)
        #expect(!model.showsKeychainCard)
        #expect(model.hasVisibleCards)
        #expect(!model.supportsStatusBarCarrier)
        #expect(!model.supportsTimeZoneOverride)

        // Unavailable cards are hidden on physical Apple devices too.
        let iosPhysical = FakeSession(device: FakeBackend.sampleDevices()[2])
        let iosModel = AppActionsModel(session: iosPhysical, store: InMemoryAppActionsStore())
        #expect(!iosModel.showsPushCard)
        #expect(!iosModel.showsPermissionsCard)
        #expect(!iosModel.showsStatusBarCard)
        #expect(!iosModel.showsCameraCard)
        #expect(!iosModel.showsKeychainCard)
        #expect(iosModel.showsDeepLinkCard)
        #expect(iosModel.showsRelaunchCard)
        #expect(iosModel.showsTargetAppCard)

        #expect(!model.availablePrivacyServices.contains(.reminders))
        #expect(!model.availablePrivacyServices.contains(.siri))
        #expect(!model.availablePrivacyServices.contains(.contactsLimited))
        #expect(!model.availablePrivacyServices.contains(.photosAdd))
        #expect(PrivacyService.all.title(for: .android) == "All Permissions")
        #expect(PrivacyService.photos.title(for: .android) == "Photos & Videos")
        #expect(PrivacyService.mediaLibrary.title(for: .android) == "Music & Audio")
        #expect(PrivacyService.motion.title(for: .android) == "Physical Activity")

        model.privacyService = .photos
        await model.changePermission(.grant)
        guard case .succeeded(let permissionMessage) = model.status(of: .permission) else {
            Issue.record("Expected permission success")
            return
        }
        #expect(permissionMessage.hasPrefix("Granted Photos & Videos for Shop · "))

        // Android ignores time zone overrides even if a stale string is set.
        model.timeZone = "Not/ATimeZone"
        model.useLocale(LocaleChoice.common.first { $0.language == "vi" })
        #expect(model.canRelaunch)
        #expect(model.launchOverrides == LaunchOverrides(language: "vi", locale: "vi_VN", timeZone: nil))
    }

    // MARK: Reports & Logcat

    @Test func reportsAndLogcatUseAndroidTerminology() {
        let session = makeAndroidSession()
        let reports = ReportsModel(session: session)
        #expect(reports.isAndroid)
        #expect(ReportsModel.Section.allCases.map { reports.title(for: $0) } == ["Crashes", "ANRs", "Logcat", "Diagnostics"])
        #expect(reports.availableSections == ReportsModel.Section.allCases)
        #expect(LogLevel.allCases.map { $0.title(for: .android) } == ["Debug", "Info", "Warn", "Error", "Fatal"])
        #expect(LogLevel.allCases.map { $0.title(for: .iOS) } == ["Debug", "Info", "Notice", "Error", "Fault"])

        let logsOnly = ReportsModel(session: ScriptedSession(base: session, capabilities: [.logs]))
        #expect(logsOnly.availableSections == [.logs])
        let reportsOnly = ReportsModel(session: ScriptedSession(base: session, capabilities: [.diagnosticReports]))
        #expect(reportsOnly.availableSections == [.crashes, .spins, .diagnostics])
    }

    // MARK: Accessibility

    @Test func accessibilityUsesTalkBackOnAndroid() {
        let session = makeAndroidSession()
        let model = AccessibilityModel(session: session, service: FakeAccessibilityService.demo())
        #expect(model.isAndroid)
        #expect(model.screenReaderName == "TalkBack")
        #expect(AccessibilityModel.Section.allCases.map { $0.title(for: .android) } == ["Audit", "TalkBack", "Elements"])
        #expect(AccessibilityModel.Section.allCases.map { $0.title(for: .iOS) } == ["Audit", "VoiceOver", "Elements"])
    }
}
