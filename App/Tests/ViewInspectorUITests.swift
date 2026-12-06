import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherLookin
import TetherViewInspector
import TetherViewProbe
@testable import Tether

/// Inspect Views…: which devices it offers, the menu item's state, and the window it opens in
/// the demo and over Lookin. Windows are never shown: every `ViewInspectorUI` here is made with
/// `showsWindows: false`.
@MainActor
struct ViewInspectorUITests {
    static func device(
        _ name: String = "Test iPhone", kind: DeviceKind = .simulator, platform: DevicePlatform = .iOS,
        state: DeviceState = .booted
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: "00000000-0000-0000-0000-00000000A001", name: name, kind: kind, platform: platform, osVersion: "26.3",
            modelName: "iPhone 17", modelIdentifier: nil, state: state, backendID: "simulator")
    }

    /// Waits for the model's first snapshot (or failure).
    private func settle(_ model: ViewInspectorModel) async {
        for _ in 0..<200 where model.state == .loading {
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    @Test func simulatorsAndEmulatorsAreSupportedAndRealDevicesWhenTheirSessionReadsTheTree() {
        // Lookin first: iPhone and iPad simulators.
        #expect(ViewInspectorUI.isSupported(Self.device(platform: .iOS)))
        #expect(ViewInspectorUI.isSupported(Self.device(platform: .iPadOS)))
        #expect(ViewInspectorUI.triesLookin(Self.device(platform: .iPadOS)))
        // Accessibility elements alone: every other simulator, and Android emulators.
        #expect(ViewInspectorUI.isSupported(Self.device(platform: .watchOS)))
        #expect(!ViewInspectorUI.triesLookin(Self.device(platform: .watchOS)))
        #expect(ViewInspectorUI.isSupported(Self.device(kind: .emulator, platform: .android)))
        #expect(!ViewInspectorUI.triesLookin(Self.device(kind: .emulator, platform: .android)))
        // A real device: only once its session says it reads the tree (the input driver).
        let phone = Self.device(kind: .physical)
        #expect(!ViewInspectorUI.triesLookin(phone))
        #expect(!ViewInspectorUI.isSupported(phone))
        #expect(!ViewInspectorUI.isSupported(phone, capabilities: [.display, .touch]))
        #expect(ViewInspectorUI.isSupported(phone, capabilities: [.display, .uiTree]))
        // An empty set is a session not yet open, not one that reads nothing.
        #expect(!ViewInspectorUI.isSupported(phone, capabilities: []))
        #expect(ViewInspectorUI.isSupported(Self.device(kind: .emulator, platform: .android), capabilities: []))
        #expect(!ViewInspectorUI.isSupported(Self.device(kind: .emulator, platform: .android), capabilities: [.display]))
    }

    @Test func onlyARunningDeviceCanBeInspected() {
        #expect(ViewInspectorUI.canInspect(Self.device()))
        #expect(!ViewInspectorUI.canInspect(Self.device(state: .shutdown)))
        #expect(!ViewInspectorUI.canInspect(Self.device(kind: .physical)))
        #expect(ViewInspectorUI.canInspect(Self.device(kind: .physical), capabilities: [.uiTree]))
    }

    @Test func theMenuItemFollowsTheDeviceAndSaysWhyItIsDisabled() {
        #expect(InspectViewsButton.isEnabled(device: Self.device(), hasInspector: true))
        #expect(!InspectViewsButton.isEnabled(device: Self.device(), hasInspector: false))
        #expect(!InspectViewsButton.isEnabled(device: nil, hasInspector: true))
        #expect(!InspectViewsButton.isEnabled(device: Self.device(state: .shutdown), hasInspector: true))
        #expect(!InspectViewsButton.isEnabled(device: Self.device(kind: .physical), hasInspector: true))
        #expect(InspectViewsButton.isEnabled(device: Self.device(kind: .physical), capabilities: [.uiTree], hasInspector: true))
        #expect(InspectViewsButton.isEnabled(device: Self.device(kind: .emulator, platform: .android), hasInspector: true))

        #expect(InspectViewsButton.help(for: Self.device(kind: .physical)).contains("input driver"))
        #expect(InspectViewsButton.help(for: Self.device(state: .shutdown)) == "Start Test iPhone to inspect its views.")
        // No SDK to add: Tether relaunches the app to read its views.
        #expect(!InspectViewsButton.help(for: Self.device()).contains("LookinServer"))
        #expect(InspectViewsButton.help(for: Self.device()).contains("relaunches"))
        #expect(InspectViewsButton.help(for: Self.device()).contains("accessibility elements"))
        let android = InspectViewsButton.help(for: Self.device(kind: .emulator, platform: .android))
        #expect(android.contains("accessibility elements") && !android.contains("LookinServer"))
    }

    @Test func theDemoHasAViewInspectorAndTestsWithoutLookinDoNot() {
        #expect(AppEnvironment.demo().viewInspector != nil)
        let bare = AppEnvironment(
            registry: DeviceRegistry(backends: []), agentServer: FakeAgentServer(), approvals: ApprovalCenter())
        #expect(bare.viewInspector == nil)
    }

    @Test func theDemoOpensTheMadeUpScreen() async {
        let ui = ViewInspectorUI(source: .demo, showsWindows: false)
        let device = Self.device()
        let model = ui.showViews(of: device)
        await settle(model)
        #expect(model.state == .loaded)
        #expect(model.title == "Notes Demo")
        #expect(model.subtitle.hasPrefix("Test iPhone · Views"))
        #expect(model.nodeCount == ViewSnapshot.demo.nodes.count)
        #expect(ui.model(for: device) === model)
        // Asking again brings the same window forward.
        #expect(ui.showViews(of: device) === model)
        model.stop()
    }

    @Test func aWindowFollowsItsSimulatorShuttingDownAndStarting() async {
        let ui = ViewInspectorUI(source: .demo, showsWindows: false)
        let model = ui.showViews(of: Self.device())
        await settle(model)
        #expect(model.state == .loaded)

        ui.deviceChanged(Self.device(state: .shutdown))
        #expect(model.state == .deviceNotRunning)
        #expect(model.snapshot == nil)

        ui.deviceChanged(Self.device(state: .booted))
        for _ in 0..<200 where model.state != .loaded {
            try? await Task.sleep(for: .milliseconds(10))
        }
        #expect(model.state == .loaded)
        model.stop()
    }

    @Test func otherDevicesAndUnopenedWindowsAreIgnored() {
        let ui = ViewInspectorUI(source: .demo, showsWindows: false)
        // Nothing open yet: nothing is made.
        ui.deviceChanged(Self.device(state: .shutdown))
        #expect(ui.model(for: Self.device()) == nil)
    }

    @Test func overLookinItSaysWhenNoAppAnswers() async {
        // Without the devices' sessions there is nothing to fall back on.
        let ui = ViewInspectorUI(source: .lookin(SilentLookinService()), showsWindows: false)
        let model = ui.showViews(of: Self.device())
        await settle(model)
        guard case .noTarget(let message) = model.state else {
            Issue.record("expected no target, got \(model.state)")
            return
        }
        #expect(!message.isEmpty)
        model.stop()
    }

    /// A registry holding one fake device, whose session reads the accessibility tree.
    private func registry(with device: DeviceDescriptor) async throws -> (DeviceRegistry, FakeSession) {
        let registry = DeviceRegistry(backends: [FakeBackend(id: device.backendID, devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: device.id) as? FakeSession)
        return (registry, session)
    }

    @Test func whenNoAppAnswersLookinTheSimulatorShowsItsAccessibilityElements() async throws {
        let device = Self.device()
        let (registry, _) = try await registry(with: device)
        let ui = ViewInspectorUI(source: .lookin(SilentLookinService()), registry: registry, showsWindows: false)
        let model = ui.showViews(of: device)
        await settle(model)
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.subtitle.hasPrefix("Test iPhone · Accessibility Elements"))
        // The fake has no app in front.
        #expect(model.note?.text == "Showing accessibility elements cut from a screenshot, not the app’s views. Open an app to inspect its views.")
        // The fake's sample screen: the application and its four elements.
        #expect(model.nodeCount == 5)
        #expect(model.snapshot?.nodes.contains { $0.className == "Button" && $0.subtitle == "Sign In" } == true)
        model.stop()
    }

    @Test func lookinOnlyTakesPrecedenceForTheForegroundApp() async throws {
        let device = Self.device()
        let (registry, session) = try await registry(with: device)
        let server = LookinApp(
            device: .simulator(device.id.rawValue), port: 47164, bundleIdentifier: "com.example.Notes", name: "Notes Demo")
        let lookin = SilentLookinService(available: [server])
        let probe = EmptyViewProbe()
        let ui = ViewInspectorUI(
            source: .lookin(lookin), registry: registry, viewProbe: probe, probeLibrary: nil, showsWindows: false)
        let model = ViewInspectorModel(source: ui.source(for: device, lookin: lookin), deviceName: device.name)
        defer { model.stop() }

        try await session.launchApp(bundleID: "com.example.Notes", options: AppLaunchOptions())
        await model.load()
        #expect(model.snapshot?.content == .views)
        #expect(model.target?.id == server.id)
        #expect(probe.calls == 0)

        try await session.launchApp(bundleID: "com.apple.Preferences", options: AppLaunchOptions())
        await model.load()
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.target?.stableKey == "com.apple.Preferences")
        #expect(probe.calls == 1)
    }

    @Test func otherDevicesShowTheirAccessibilityElementsWithoutAskingLookin() async throws {
        let device = Self.device("Test Pixel", kind: .emulator, platform: .android)
        let (registry, _) = try await registry(with: device)
        let lookin = CountingLookinService()
        let ui = ViewInspectorUI(source: .lookin(lookin), registry: registry, showsWindows: false)
        let model = ui.showViews(of: device)
        await settle(model)
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.note == ViewInspectorUI.elementsNote)
        #expect(lookin.calls == 0)
        model.stop()
    }

    // MARK: Tether's view probe

    static let library = URL(filePath: "/Users/someone/Tether.app/Contents/Resources/TetherViewProbe.dylib")

    @Test func simulatorsOfferToRelaunchTheAppInFrontWithTheProbe() async throws {
        let device = Self.device()
        let (registry, session) = try await registry(with: device)
        try await session.launchApp(bundleID: "com.example.Notes", options: AppLaunchOptions())
        let ui = ViewInspectorUI(
            source: .lookin(SilentLookinService()), registry: registry, viewProbe: EmptyViewProbe(),
            probeLibrary: Self.library, showsWindows: false)
        let model = ui.showViews(of: device)
        await settle(model)
        // The window asks first, rather than quietly showing the elements.
        guard case .relaunchOffered(let offer) = model.state else {
            Issue.record("expected the offer to relaunch, got \(model.state)")
            return
        }
        #expect(offer.subjectName == "Notes Demo")
        #expect(model.snapshot == nil)
        // Choosing the elements shows them, with the relaunch still on offer in the note.
        model.showElementsInstead()
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .accessibilityElements)
        let note = try #require(model.note)
        #expect(note.text == "Showing accessibility elements cut from a screenshot, not the app’s views. Relaunch Notes Demo from Tether to see its views.")
        #expect(note.action?.title == "Relaunch to Inspect")
        #expect(note.action?.subject == "com.example.Notes")
        // Showing the window launched nothing.
        #expect(session.events.filter { $0 == .launch("com.example.Notes") }.count == 1)
        model.stop()
    }

    @Test func systemAppsAndAMissingLibraryAreNotOfferedARelaunch() async throws {
        let device = Self.device()
        let (registry, session) = try await registry(with: device)
        try await session.launchApp(bundleID: "com.apple.Preferences", options: AppLaunchOptions())
        let ui = ViewInspectorUI(
            source: .lookin(SilentLookinService()), registry: registry, viewProbe: EmptyViewProbe(),
            probeLibrary: Self.library, showsWindows: false)
        let model = ui.showViews(of: device)
        await settle(model)
        #expect(model.note?.action == nil)
        #expect(model.note?.text.contains("part of the system") == true)
        model.stop()

        try await session.launchApp(bundleID: "com.example.Notes", options: AppLaunchOptions())
        let missing = ViewInspectorUI(
            source: .lookin(SilentLookinService()), registry: registry, viewProbe: EmptyViewProbe(), probeLibrary: nil,
            showsWindows: false)
        let other = missing.showViews(of: device)
        await settle(other)
        #expect(other.note?.action == nil)
        #expect(other.note?.text.contains("missing") == true)
        other.stop()
    }

    @Test func relaunchingGoesThroughTheSessionsOwnLaunch() async throws {
        let device = Self.device()
        let (_, session) = try await registry(with: device)
        try await ViewInspectorUI.relaunch(
            "com.example.Notes", environment: ["DYLD_INSERT_LIBRARIES": Self.library.path], on: session)
        #expect(session.events.contains(.launch("com.example.Notes")))
    }

    @Test func otherDevicesNeverAskTheProbe() async throws {
        let device = Self.device("Test Pixel", kind: .emulator, platform: .android)
        let (registry, _) = try await registry(with: device)
        let probe = EmptyViewProbe()
        let ui = ViewInspectorUI(
            source: .lookin(CountingLookinService()), registry: registry, viewProbe: probe, probeLibrary: Self.library,
            showsWindows: false)
        let model = ui.showViews(of: device)
        await settle(model)
        #expect(model.note == ViewInspectorUI.elementsNote)
        #expect(probe.calls == 0)
        model.stop()
    }

    @Test func launchSelectionFindsAViewByItsTextOrClass() throws {
        let snapshot = ViewSnapshot.demo
        let button = try #require(ViewInspectorUI.firstNode(matching: "Open", in: snapshot))
        #expect(button.className == "UIButton")
        #expect(ViewInspectorUI.firstNode(matching: "UITabBar", in: snapshot)?.className == "UITabBar")
        #expect(ViewInspectorUI.firstNode(matching: "none", in: snapshot) == nil)
        #expect(ViewInspectorUI.firstNode(matching: "", in: snapshot) == nil)
    }
}

/// A Lookin service that counts how often it is asked for apps, and finds none.
private final class CountingLookinService: LookinService {
    private let count = Mutex(0)
    var calls: Int { count.withLock { $0 } }

    func apps(on device: LookinDevice) async throws -> [LookinApp] {
        count.withLock { $0 += 1 }
        return []
    }
    func hierarchy(of app: LookinApp) async throws -> LookinHierarchy { throw SilentLookinService.Unused() }
    func attributes(of app: LookinApp, layerOID: UInt64) async throws -> [LookinAttributeGroup] {
        throw SilentLookinService.Unused()
    }
    func image(of app: LookinApp, layerOID: UInt64, scope: LookinImageScope) async throws -> LookinImage {
        throw SilentLookinService.Unused()
    }
    func screenshot(of app: LookinApp) async throws -> LookinImage { throw SilentLookinService.Unused() }
    func read(_ requests: [LookinPropertyRequest], in app: LookinApp) async throws -> [String?] {
        throw SilentLookinService.Unused()
    }
    func modify(_ modification: LookinModification, in app: LookinApp) async throws -> LookinModificationResult {
        throw SilentLookinService.Unused()
    }
}

/// A Lookin service with scripted discovery and an empty hierarchy for any app it finds.
private struct SilentLookinService: LookinService {
    struct Unused: Error {}

    var available: [LookinApp] = []

    func apps(on device: LookinDevice) async throws -> [LookinApp] { available }
    func hierarchy(of app: LookinApp) async throws -> LookinHierarchy { LookinHierarchy(app: app, windows: []) }
    func attributes(of app: LookinApp, layerOID: UInt64) async throws -> [LookinAttributeGroup] { throw Unused() }
    func image(of app: LookinApp, layerOID: UInt64, scope: LookinImageScope) async throws -> LookinImage { throw Unused() }
    func screenshot(of app: LookinApp) async throws -> LookinImage { throw Unused() }
    func read(_ requests: [LookinPropertyRequest], in app: LookinApp) async throws -> [String?] { throw Unused() }
    func modify(_ modification: LookinModification, in app: LookinApp) async throws -> LookinModificationResult {
        throw Unused()
    }
}

/// A view probe with no probed apps, counting how often it is asked.
private final class EmptyViewProbe: ViewProbeService {
    struct Unused: Error {}
    private let count = Mutex(0)
    var calls: Int { count.withLock { $0 } }

    func launchEnvironment(
        for device: ViewProbeDevice, bundleIdentifier: String, library: URL, merging environment: [String: String]
    ) throws -> [String: String] {
        count.withLock { $0 += 1 }
        return environment.merging(["DYLD_INSERT_LIBRARIES": library.path]) { _, new in new }
    }
    func apps(on device: ViewProbeDevice) async throws -> [ViewProbeApp] {
        count.withLock { $0 += 1 }
        return []
    }
    func hierarchy(of app: ViewProbeApp) async throws -> ViewProbeHierarchy { throw Unused() }
    func details(of app: ViewProbeApp, id: UInt64) async throws -> ViewProbeDetails { throw Unused() }
    func layerImage(of app: ViewProbeApp, layerID: UInt64) async throws -> ViewProbeImage { throw Unused() }
    func screenshot(of app: ViewProbeApp) async throws -> ViewProbeImage { throw Unused() }
}
