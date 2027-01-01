import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting
import TetherViewInspector
@testable import Tether

/// The `--demo` app shows Lakeside: its devices are a person's, each mirror shows a picture of
/// Lakeside, and every inspector tab shows Lakeside's data. The unit-test host keeps the fakes'.
@MainActor
struct LakesideDemoTests {
    private static let app = LaunchOptions(arguments: ["Tether", "--demo"], environment: [:])
    private static let host = LaunchOptions(arguments: ["Tether"], environment: ["XCTestConfigurationFilePath": "x"])

    private func withDefaults(
        _ values: [String: Any], _ body: @MainActor (UserDefaults) async throws -> Void
    ) async throws {
        let suite = "LakesideDemoTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        for (key, value) in values { defaults.set(value, forKey: key) }
        try await body(defaults)
    }

    // MARK: Devices

    @Test func theDemoListsAPersonsDevicesAndTheTestHostKeepsTheFakes() async throws {
        try await withDefaults([DemoContent.duoKey: true, DemoContent.canvasKey: true]) { defaults in
            let devices = try await DemoContent.backend(options: Self.app, defaults: defaults).devices()
            #expect(devices.map(\.name) == [
                "iPhone 17", "iPad (A16)", "Apple Watch Series 11 (46mm)", "Test iPhone", "iPhone Duo", "Pixel 9",
            ])
            for device in devices {
                #expect(!device.name.localizedCaseInsensitiveContains("fake"))
                #expect(!device.id.rawValue.localizedCaseInsensitiveContains("fake"))
            }
            // The canvas runs the iPad, the watch and the emulator.
            #expect(devices.filter(\.isBooted).count == 5)

            let hostDevices = try await DemoContent.backend(options: Self.host, defaults: defaults).devices()
            #expect(hostDevices == FakeBackend.sampleDevices())
        }
    }

    @Test func theDemoCanvasCannotDispatchToTheDisplayedSocket() async throws {
        try await withDefaults([DemoContent.canvasKey: true]) { defaults in
            let demo = AppEnvironment.make(for: Self.app)
            let server = try #require(demo.agentServer as? FakeAgentServer)
            server.setStatus(.running(clientCount: 1))
            let model = ServerModel(server: server, address: demo.serverAddress, defaults: defaults)
            #expect(model.isRunning)
            #expect(model.address != nil)
            #expect(model.clientEndpoint == .unavailable)
            let reason = try #require(CanvasComparison.unavailableReason(model.clientEndpoint))
            #expect(reason.contains("demo mode"))

            let devices = try await DemoContent.backend(options: Self.app, defaults: defaults).devices()
            let phone = try #require(devices.first { $0.isBooted && $0.platform == .iOS && $0.kind == .simulator })
            let emulator = try #require(devices.first { $0.isBooted && $0.kind == .emulator })
            let file = URL.temporaryDirectory.appending(path: "comparison.yaml")
            for failure in [nil, "failure.json"] as [String?] {
                let ids = failure == nil ? [phone.id, emulator.id] : [emulator.id]
                let rows = Dictionary(uniqueKeysWithValues: ids.map { ($0.rawValue, "current") })
                let outcome = try await CanvasComparison.dispatch(
                    endpoint: model.clientEndpoint, file: file, ids: ids, failure: failure, registrations: rows
                ) { _ in
                    Issue.record("A demo comparison must never launch the bundled client")
                    return ProcessOutcome(status: 1)
                }
                #expect(outcome == nil)
            }
        }
    }

    @Test(arguments: [false, true])
    func theCanvasDemoChecksTheSelectedEmulator(longContent: Bool) async throws {
        try await withDefaults([DemoContent.canvasKey: true, DemoContent.longContentKey: longContent]) { defaults in
            let backend = DemoContent.backend(options: Self.app, defaults: defaults)
            let devices = try await backend.devices()
            let emulator = try #require(devices.first { $0.kind == .emulator })
            let generation = try #require(emulator.emulatorGeneration)
            #expect(!generation.isEmpty)
            let session = try await backend.openEmulatorSession(for: emulator.id, generation: generation)
            #expect(session.device.emulatorGeneration == generation)
            await #expect(throws: DeviceError.deviceNotFound(emulator.id.rawValue)) {
                try await backend.openEmulatorSession(for: emulator.id, generation: "another")
            }
        }
    }

    @Test(arguments: LakesideScreens.Screen.allCases)
    func eachBundledPictureFitsItsScreen(_ screen: LakesideScreens.Screen) throws {
        let screens = LakesideScreens.main
        let layout = screens.layout(of: screen)
        #expect(layout.pointSize.width > 0 && layout.pointSize.height > 0 && layout.scale >= 2)
        let pixels = screens.pixelSize(of: screen)
        #expect(pixels.width == pixels.width.rounded() && pixels.height == pixels.height.rounded())
        // The watch has a dark picture only, as watchOS has one appearance; it stands for both.
        let pictures = try #require(screens.pictures(of: screen))
        for appearance in Appearance.allCases {
            // The Duo's inner screen is held sideways: its picture is a landscape one.
            let (image, fits) = try #require(pictures.picture(for: appearance, landscape: screen == .duoInner))
            #expect(fits)
            // The picture has the upright screen's shape, within a pixel's rounding.
            let upright = screen == .duoInner ? CGSize(width: pixels.height, height: pixels.width) : pixels
            let ratio = Double(image.width) / Double(image.height)
            #expect(abs(ratio - upright.width / upright.height) < 0.02, "\(screen) \(appearance)")
        }
    }

    @Test(arguments: LakesideScreens.Screen.allCases)
    func eachElementLiesOnItsScreen(_ screen: LakesideScreens.Screen) {
        let layout = LakesideScreens.main.layout(of: screen)
        let bounds = CGRect(origin: .zero, size: layout.pointSize)
        for element in layout.elements {
            #expect(bounds.contains(element.rect), "\(screen): \(element.label ?? element.role)")
            #expect(element.rect.width > 0 && element.rect.height > 0)
        }
        let tree = LakesideScreens.main.uiTree(of: screen)
        #expect(tree.children.count == layout.elements.count)
    }

    @Test func eachDeviceOpensWithLakesideOnItsScreen() async throws {
        try await withDefaults([DemoContent.duoKey: true, DemoContent.canvasKey: true, "DemoAppearance": "dark"]) { defaults in
            let backend = DemoContent.backend(options: Self.app, defaults: defaults)
            for device in try await backend.devices() where device.isBooted {
                let session = try #require(try await backend.openSession(for: device.id) as? FakeSession)
                let apps = try await session.installedApps()
                #expect(apps.contains { $0.name == Lakeside.name && $0.isDeveloperApp }, "\(device.name)")
                let screen = LakesideScreens.Screen(device: device)
                let layout = LakesideScreens.main.layout(of: screen)
                let size = try #require(session.display?.info.pointSize)
                // Within the rounding of a screen whose points are not whole pixels (the Pixel's).
                #expect(abs(size.width - layout.pointSize.width) < 0.01, "\(device.name)")
                #expect(abs(size.height - layout.pointSize.height) < 0.01, "\(device.name)")
                #expect(try await session.uiTree().label == Lakeside.name)
            }
        }
    }

    /// `-DemoFramesPerSecond` moves the screens, in frames that carry the time they were drawn at.
    @Test(.timeLimit(.minutes(1)))
    func theScreensMoveOnlyWhenAskedTo() async throws {
        try await withDefaults([DemoContent.framesPerSecondKey: 30.0, DemoContent.frameJitterKey: 2.0]) { defaults in
            let backend = DemoContent.backend(options: Self.app, defaults: defaults)
            let session = try #require(try await backend.openSession(for: Lakeside.iPhoneID) as? FakeSession)
            defer { session.fakeDisplay.stopAnimating() }
            #expect(session.fakeDisplay.isAnimating)
            let moving = await session.fakeDisplay.frames().first { @Sendable in $0.sourceTime != nil }
            #expect(moving != nil)

            let hostBackend = DemoContent.backend(options: Self.host, defaults: defaults)
            let still = try #require(try await hostBackend.openSession(for: "FAKE-IPHONE") as? FakeSession)
            #expect(!still.fakeDisplay.isAnimating)
        }
        try await withDefaults([:]) { defaults in
            let backend = DemoContent.backend(options: Self.app, defaults: defaults)
            let session = try #require(try await backend.openSession(for: Lakeside.iPhoneID) as? FakeSession)
            #expect(!session.fakeDisplay.isAnimating)
        }
    }

    // MARK: Inspector tabs

    @Test func reportsAndLogsAreLakesides() async throws {
        let reports = LakesideContent.reports()
        let crash = try #require(reports.first { $0.kind == .crash })
        #expect(crash.processName == "LakesideDemo" && crash.bundleID == Lakeside.bundleID)
        let contents = try #require(LakesideContent.reportContents(osVersion: "26.3")[crash.id])
        let text = String(decoding: contents, as: UTF8.self)
        #expect(text.contains("Lakeside demo crash (lakeside-demo://crash)"))
        #expect(text.contains("DemoModel.open"))

        let logs = LakesideContent.logs(platform: .iOS)
        #expect(logs.contains { $0.message.hasPrefix("reserve booked id=LK-2048") })
        #expect(logs.contains { $0.level == .error && $0.message.hasPrefix("reserve failed status=422") })
        #expect(logs.contains { $0.subsystem == Lakeside.bundleID })
    }

    @Test func networkShowsLakesidesBookings() async throws {
        let service = FakeNetworkCaptureService()
        LakesideContent.loadTraffic(into: service, for: Lakeside.iPhoneID)
        let requests = await service.requests(for: Lakeside.iPhoneID)
        #expect(requests.count == 4)
        #expect(requests.allSatisfy { $0.method == "POST" && $0.url.hasSuffix("/bookings") })
        #expect(requests.compactMap(\.status) == [201, 422, 201])
    }

    @Test func buildAndAppActionsAreLakesides() async throws {
        let build = LakesideContent.buildService()
        #expect(try await build.schemes(for: LakesideContent.workspaceURL) == ["Lakeside", "Lakeside Watch"])
        let settings = LakesideContent.buildSettings(for: Lakeside.devices())
        #expect(settings.settings(for: Lakeside.iPhoneID)?.scheme == "Lakeside")

        let actions = LakesideContent.appActions()
        let payload = try #require(actions.savedPayloads().first)
        #expect(payload.json.contains(#""Simulator Target Bundle": "com.example.LakesideDemo""#))
        #expect(try JSONSerialization.jsonObject(with: Data(payload.json.utf8)) is [String: Any])
        #expect(actions.savedLinks().map(\.url).contains("lakeside-demo://crash"))
    }

    @Test func accessibilityAndAgentActivityAreLakesides() async throws {
        let session = FakeSession(device: Lakeside.devices()[0])
        let service = LakesideContent.accessibility()
        let stops = try await service.voiceOverStops(session)
        #expect(stops.map(\.label).contains("Reserve"))
        #expect(stops.contains { $0.isHeading && $0.label == "Lakeside Cabin" })

        let activity = LakesideContent.agentActivity()
        #expect(activity.map(\.tool).contains("launch_app"))
        #expect(activity.first?.summary == "Launch \(Lakeside.bundleID)")
        #expect(activity.allSatisfy { $0.deviceID == Lakeside.iPhoneID && $0.outcome == .succeeded })
        // Reserve is tapped at its centre, written as Tether's core writes a point.
        let reserve = try #require(LakesideScreens.main.layout(of: .iPhone).elements.first { $0.identifier == "reserve" })
        #expect(activity.contains { $0.summary == "Tap (\(Int(reserve.rect.midX.rounded())), \(Int(reserve.rect.midY.rounded())))" })
    }

    @Test func theViewInspectorShowsLakesidesListing() async throws {
        let source = try #require(Lakeside.viewSnapshotSource(appearance: .dark))
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)
        #expect(snapshot.appName == Lakeside.name)
        let all = snapshot.nodes
        #expect(all.contains { $0.className.hasPrefix("_UIHostingView") })
        let layers = all.filter { $0.image != nil }
        #expect(layers.count >= LakesideScreens.main.layout(of: .iPhone).elements.count)
    }
}
