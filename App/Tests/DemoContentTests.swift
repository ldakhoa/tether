import AppKit
import Foundation
import Observation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherTheme
@testable import Tether

/// The demo's App Actions tab works: its simulator offers the actions, and there is something
/// saved to show.
@MainActor
struct DemoAppActionsTests {
    @Test func theDemoSimulatorOffersAppActions() async throws {
        let backend = DemoContent.backend()
        let session = try await backend.openSession(for: "FAKE-IPHONE")
        let model = AppActionsModel(session: session, store: AppEnvironment.demo().appActions)
        await model.refresh()

        for action in AppActionsModel.Action.allCases {
            #expect(model.unsupportedReason(for: action) == nil)
        }
        #expect(model.targetApp?.bundleID == "com.example.Notes")
        #expect(model.canSendPush)
        #expect(!model.savedPayloads.isEmpty)
        #expect(!model.savedLinks.isEmpty)
    }

    @Test func nothingIsPerformedOnTheDemoSimulator() async throws {
        let session = try #require(try await DemoContent.backend().openSession(for: "FAKE-IPHONE") as? FakeSession)
        let model = AppActionsModel(session: session, store: InMemoryAppActionsStore())
        await model.refresh()
        await model.sendPush()
        await model.resetKeychain()
        #expect(model.status(of: .push) != nil)
        // The fake only writes down what it was asked.
        #expect(session.events == [
            .push(Data(PushPayload.example.utf8), bundleID: "com.example.Notes"),
            .keychainReset,
        ])
    }

    /// Editing an app's preferences stays off: the demo's devices keep none.
    @Test func theDemoSimulatorDoesNotOfferUserDefaults() async throws {
        let session = try #require(try await DemoContent.backend().openSession(for: "FAKE-IPHONE") as? any AppActionsSession)
        #expect(!session.appActions.contains(.userDefaults))
        #expect(!AppsModel(session: session).canEditUserDefaults(AppInfo(bundleID: "com.example.Notes", name: "Notes Demo")))
    }

    /// The tab at the size of the inspector column in the published screenshots, for review. The
    /// image is written only when `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set
    /// `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise the test only checks that it renders.
    @Test func theDemoAppActionsTabRenders() async throws {
        let session = try await DemoContent.backend().openSession(for: "FAKE-IPHONE")
        let model = AppActionsModel(session: session, store: AppEnvironment.demo().appActions)
        await model.refresh()
        // The inspector column gives the tab its background; here the window's stands in.
        let tab = AppActionsTab(model: model).background(Color(nsColor: .windowBackgroundColor))
        try renderInWindow(tab, size: CGSize(width: 280, height: 708), name: "demo-app-actions-dark")
    }

    /// The Settings tab of an Android emulator, with its Battery and Emulated Network sections,
    /// for review; written to `TETHER_SNAPSHOT_DIR` as the App Actions tab is.
    @Test func anEmulatorsSettingsTabRendersItsBatteryAndNetworkLink() async throws {
        let session = FakeSession(device: DeviceDescriptor(
            id: "00000000-0000-0000-0000-00000000A001", name: "Test Pixel", kind: .emulator, platform: .android,
            osVersion: "15", modelName: "Pixel 9", state: .booted, backendID: "android"
        ))
        for setting: DeviceSetting in [
            .batteryLevel(37), .charger(.none), .batteryStatus(.discharging),
            .networkSpeed(NetworkSpeed.preset("edge")!),
            .networkLatency(NetworkLatency(minimumMilliseconds: 100, maximumMilliseconds: 300)),
        ] {
            try await session.apply(setting)
        }
        let model = DeviceSettingsModel(session: session)
        await model.refresh()
        #expect(model.state?.batteryLevel == 37)
        let tab = DeviceSettingsTab(model: model).background(Color(nsColor: .windowBackgroundColor))
        try renderInWindow(tab, size: CGSize(width: 280, height: 1100), name: "emulator-settings-dark")
    }

    /// A SwiftUI view is drawn partly by AppKit, which `ImageRenderer` leaves out: render a
    /// hosting view's layer in a window that is never shown.
    private func renderInWindow(_ view: some View, size: CGSize, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, .dark)
            .frame(width: size.width, height: size.height))
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.wantsLayer = true
        let appearance = NSAppearance(named: .darkAqua)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.contentView = hosting
        defer { window.contentView = nil }
        hosting.layoutSubtreeIfNeeded()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.3))
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        let layer = try #require(hosting.layer)
        let bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * 2), pixelsHigh: Int(size.height * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        let context = try #require(NSGraphicsContext(bitmapImageRep: bitmap)).cgContext
        context.scaleBy(x: 2, y: 2)
        if hosting.isFlipped {
            context.translateBy(x: 0, y: size.height)
            context.scaleBy(x: 1, y: -1)
        }
        appearance?.performAsCurrentDrawingAppearance { layer.render(in: context) }
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        guard let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"] else { return }
        let url = URL(filePath: folder, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        try data.write(to: url.appending(path: "\(name).png"))
    }
}

/// `-DemoDuo YES`: the demo lists an iPhone Duo that folds as a simulator does, for recording the
/// fold clip.
@MainActor
struct DemoDuoTests {
    private static let app = LaunchOptions(arguments: ["Tether", "--demo"], environment: [:])

    private func withDefaults(duo: Bool, _ body: @MainActor (UserDefaults) async throws -> Void) async throws {
        let suite = "DemoDuoTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(duo, forKey: DemoContent.duoKey)
        try await body(defaults)
    }

    @Test func theDuoIsListedOnlyWhenAskedFor() async throws {
        try await withDefaults(duo: true) { defaults in
            let devices = try await DemoContent.backend(options: Self.app, defaults: defaults).devices()
            let duo = try #require(devices.first { $0.id == Lakeside.duoID })
            #expect(duo.isBooted && DeviceShapeCatalog.isFoldable(duo) && duo.name == "iPhone Duo")
            // The other demo devices stay as they are.
            #expect(devices.filter { $0.id != duo.id } == Lakeside.devices())
            // The test host never lists it.
            let host = LaunchOptions(arguments: ["Tether"], environment: ["XCTestConfigurationFilePath": "x"])
            #expect(try await DemoContent.backend(options: host, defaults: defaults).devices() == FakeBackend.sampleDevices())
        }
        try await withDefaults(duo: false) { defaults in
            let devices = try await DemoContent.backend(options: Self.app, defaults: defaults).devices()
            #expect(devices == Lakeside.devices())
        }
    }

    @Test func theRealIPhoneIsConnectedOnlyForTheNetworkSetup() async throws {
        try await withDefaults(duo: false) { defaults in
            defaults.set("setup", forKey: DemoLaunchState.networkModeKey)
            #expect(DemoLaunchState.networkStartsOnProxy(options: Self.app, defaults: defaults))
            let devices = try await DemoContent.backend(options: Self.app, defaults: defaults).devices()
            let phone = try #require(devices.first { $0.id == Lakeside.phoneID })
            #expect(phone.kind == .physical && phone.isBooted && phone.unavailabilityReason == nil)
            defaults.set("proxy", forKey: DemoLaunchState.networkModeKey)
            #expect(DemoLaunchState.networkStartsOnProxy(options: Self.app, defaults: defaults))
            let others = try await DemoContent.backend(options: Self.app, defaults: defaults).devices()
            #expect(others == Lakeside.devices())
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func theMirrorShowsTheDuosInnerScreenWhenItOpens() async throws {
        try await withDefaults(duo: true) { defaults in
            let registry = DeviceRegistry(backends: [DemoContent.backend(options: Self.app, defaults: defaults)])
            _ = await registry.refresh()
            let mirror = MirrorModel(device: Lakeside.duo(), registry: registry)
            mirror.connect()
            defer { mirror.stopMirroring() }
            try await waitUntil { mirror.phase == .live && mirror.posture != nil }
            #expect(mirror.activeDisplayName == "Cover")
            #expect(mirror.display?.info.pointSize == CGSize(width: 466, height: 678))
            #expect(mirror.orientation == .portrait)

            mirror.fold(.posture(.open))
            try #require(mirror.pendingFold == .posture(.open))
            try await waitUntil { mirror.pendingFold == nil }
            #expect(mirror.activeDisplayName == "Inner")
            #expect(mirror.display?.info.pointSize == CGSize(width: 669, height: 951))
            // The inner panel draws sideways: the picture is upright after a quarter turn.
            #expect(mirror.orientation == .landscapeRight)
            #expect(mirror.posture?.posture == .open)

            mirror.fold(.posture(.closed))
            try #require(mirror.pendingFold == .posture(.closed))
            try await waitUntil { mirror.pendingFold == nil }
            #expect(mirror.activeDisplayName == "Cover")
            #expect(mirror.orientation == .portrait)
            #expect(mirror.posture?.posture == .closed)
        }
    }

    private func waitUntil(_ condition: @escaping @MainActor @Sendable () -> Bool) async throws {
        let changes = Observations { condition() }
        let ready = await changes.first { @Sendable in $0 }
        try #require(ready == true)
    }
}
