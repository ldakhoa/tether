import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

struct SimulatorOrientationTests {
    @Test(arguments: DeviceOrientation.allCases)
    func wireNamesRoundTrip(orientation: DeviceOrientation) {
        #expect(SimulatorOrientation.orientation(fromWire: SimulatorOrientation.wireName(for: orientation)) == orientation)
    }

    @Test(arguments: [
        (DeviceOrientation.portrait, TSBDigitizerEdge.bottom),
        (.landscapeLeft, .left),
        (.portraitUpsideDown, .top),
        (.landscapeRight, .right),
    ])
    func homeGestureUsesNativeBottomEdge(orientation: DeviceOrientation, expected: TSBDigitizerEdge) {
        let size = CGSize(width: 402, height: 874)
        let upright = orientation.uprightSize(for: size)
        let edge = orientation.nativePoint(for: CGPoint(x: upright.width / 2, y: upright.height - 0.5), in: size)
        let content = orientation.nativePoint(for: CGPoint(x: upright.width / 2, y: upright.height - 20), in: size)
        #expect(SimulatorMapping.digitizerHomeEdge(for: edge, in: size, orientation: orientation) == expected)
        #expect(SimulatorMapping.digitizerHomeEdge(for: content, in: size, orientation: orientation) == .none)
    }

    @Test func aTurnedInterfaceIsHitTestedInTheDisplaysOwnSpace() {
        // An iPad Pro 11-inch turned left: a button near the right end of the wide interface is
        // past the right edge of the portrait display, so asking there as is finds nothing.
        let native = CGSize(width: 834, height: 1210)
        let wide = CGSize(width: 1210, height: 834)
        let button = CGPoint(x: 1017, y: 89.5)
        let point = SimulatorOrientation.hitTestPoint(button, interfaceSize: wide, device: .landscapeLeft, nativeSize: native, platform: .iPadOS)
        #expect(point == CGPoint(x: 744.5, y: 1017))
        #expect(CGRect(origin: .zero, size: native).contains(point))
        // The status bar's clock, at the top left of the interface, is at the display's right edge.
        let clock = SimulatorOrientation.hitTestPoint(CGPoint(x: 52, y: 16), interfaceSize: wide, device: .landscapeLeft, nativeSize: native, platform: .iPadOS)
        #expect(CGRect(x: 809.5, y: 25, width: 17, height: 54.5).contains(clock))
    }

    @Test func anUprightInterfaceIsHitTestedWhereItIs() {
        let native = CGSize(width: 402, height: 874)
        let point = CGPoint(x: 100, y: 300)
        #expect(SimulatorOrientation.hitTestPoint(point, interfaceSize: native, device: .portrait, nativeSize: native, platform: .iOS) == point)
        // The Home Screen stays portrait while the phone is turned.
        #expect(SimulatorOrientation.hitTestPoint(point, interfaceSize: native, device: .landscapeLeft, nativeSize: native, platform: .iOS) == point)
    }

    @Test func flatAndUnknownHaveNoOrientation() {
        #expect(SimulatorOrientation.orientation(fromWire: "faceUp") == nil)
        #expect(SimulatorOrientation.orientation(fromWire: "unknown") == nil)
    }

    @Test func homeScreenStaysPortraitInLandscape() {
        let tall = CGRect(x: 0, y: 0, width: 402, height: 874)
        let wide = CGRect(x: 0, y: 0, width: 874, height: 402)
        #expect(SimulatorOrientation.interfaceOrientation(device: .landscapeLeft, applicationFrame: tall, platform: .iOS) == .portrait)
        #expect(SimulatorOrientation.interfaceOrientation(device: .landscapeLeft, applicationFrame: wide, platform: .iOS) == .landscapeLeft)
        #expect(SimulatorOrientation.interfaceOrientation(device: .portraitUpsideDown, applicationFrame: tall, platform: .iOS) == .portrait)
        #expect(SimulatorOrientation.interfaceOrientation(device: .portraitUpsideDown, applicationFrame: tall, platform: .iPadOS) == .portraitUpsideDown)
    }

    @Test func landscapeRectMapsBackToNativeSpace() {
        let native = CGSize(width: 402, height: 874)
        for orientation in DeviceOrientation.allCases {
            let upright = CGRect(x: 100, y: 40, width: 80, height: 30)
            let nativeRect = SimulatorOrientation.nativeRect(fromUpright: upright, orientation: orientation, nativeSize: native)
            // The rect's centre must be the native point the orientation maps the upright centre to.
            let expected = orientation.nativePoint(for: CGPoint(x: upright.midX, y: upright.midY), in: native)
            #expect(abs(nativeRect.midX - expected.x) < 0.001 && abs(nativeRect.midY - expected.y) < 0.001)
            #expect(nativeRect.width * nativeRect.height == upright.width * upright.height)
        }
    }
}

struct AccessibilityMergeTests {
    @Test func extrasGoUnderTheSmallestContainingContainer() {
        let leaf = UIElement(role: "Button", label: "native", frame: CGRect(x: 0, y: 0, width: 10, height: 10))
        let web = UIElement(role: "Group", label: "web area", frame: CGRect(x: 0, y: 100, width: 400, height: 400), children: [leaf])
        let root = UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 400, height: 800), children: [web])
        let heading = UIElement(role: "Heading", label: "Title", frame: CGRect(x: 10, y: 120, width: 100, height: 20))
        let status = UIElement(role: "StaticText", label: "9:41", frame: CGRect(x: 10, y: 5, width: 40, height: 20))
        let merged = AccessibilityConversion.merge([heading, status], into: root)
        #expect(merged.children.map(\.label) == ["web area", "9:41"])
        #expect(merged.children[0].children.map(\.label) == ["native", "Title"])
    }

    @Test func barItemsStayOutOfContentScrolledUnderTheBar() {
        // A form scrolled so that a segmented control sits under the navigation bar.
        let tabs = UIElement(role: "TabGroup", frame: CGRect(x: 32, y: 100, width: 338, height: 31))
        let row = UIElement(role: "Button", label: "Row", frame: CGRect(x: 16, y: 140, width: 370, height: 54))
        let content = UIElement(role: "Group", label: "content", frame: CGRect(x: 0, y: 62, width: 402, height: 812), children: [tabs, row])
        let root = UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [content])
        let close = UIElement(role: "Button", label: "Close", frame: CGRect(x: 20, y: 82, width: 77, height: 36))
        let title = UIElement(role: "Heading", label: "Edit Item", frame: CGRect(x: 157, y: 90, width: 88, height: 21))
        let segment = UIElement(role: "RadioButton", label: "Second", frame: CGRect(x: 145, y: 120, width: 112, height: 10))
        let merged = AccessibilityConversion.merge([close, title, segment], into: root)
        #expect(merged.children.map(\.label) == ["content", "Close", "Edit Item"])
        // Something reaching below the bars still goes where its centre is.
        #expect(merged.children[0].children[0].children.map(\.label) == ["Second"])
    }

    @Test func barItemsStayInAWindowThatStartsAtTheTop() {
        let window = UIElement(role: "Group", label: "window", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [
            UIElement(role: "Button", label: "Row", frame: CGRect(x: 16, y: 300, width: 370, height: 54)),
        ])
        let root = UIElement(role: "Application", frame: CGRect(x: 0, y: 0, width: 402, height: 874), children: [window])
        let back = UIElement(role: "Button", label: "Back", frame: CGRect(x: 16, y: 62, width: 44, height: 44))
        let merged = AccessibilityConversion.merge([back], into: root)
        #expect(merged.children[0].children.map(\.label) == ["Row", "Back"])
    }
}

struct SimulatorSettingsParsingTests {
    private func output(_ text: String, status: Int32 = 0) -> ProcessOutput {
        ProcessOutput(status: status, standardOutput: text + "\n", standardError: "")
    }

    @Test func simctlUIValues() {
        #expect(SimulatorSettings.parseAppearance(output("dark")) == .dark)
        #expect(SimulatorSettings.parseAppearance(output("unsupported")) == nil)
        #expect(SimulatorSettings.parseAppearance(output("light", status: 1)) == nil)
        #expect(SimulatorSettings.parseContentSize(output("accessibility-extra-large")) == .accessibilityExtraLarge)
        #expect(SimulatorSettings.parseContentSize(output("unknown")) == nil)
        #expect(SimulatorSettings.parseIncreaseContrast(output("enabled")) == true)
        #expect(SimulatorSettings.parseIncreaseContrast(output("disabled")) == false)
        #expect(SimulatorSettings.parseIncreaseContrast(output("unsupported")) == nil)
    }

    @Test func accessibilitySwitchesDefaultToOff() {
        #expect(SimulatorSettings.switchValue(.reduceMotion, in: nil) == false)
        #expect(SimulatorSettings.switchValue(.reduceMotion, in: [:]) == false)
        #expect(SimulatorSettings.switchValue(.reduceMotion, in: ["ReduceMotionEnabled": true]) == true)
        #expect(SimulatorSettings.switchValue(.showBorders, in: ["ButtonShapesEnabled": NSNumber(value: 0)]) == false)
        #expect(SimulatorSettings.switchValue(.reduceTransparency, in: ["EnhancedBackgroundContrastEnabled": "odd"]) == nil)
    }

    @Test func exportedDomainParses() {
        let plist = """
            <?xml version="1.0" encoding="UTF-8"?>
            <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
            <plist version="1.0"><dict><key>ReduceMotionEnabled</key><true/></dict></plist>
            """
        let dictionary = SimulatorGuest.dictionary(fromPlist: plist)
        #expect(SimulatorSettings.switchValue(.reduceMotion, in: dictionary) == true)
        #expect(SimulatorGuest.dictionary(fromPlist: "") == nil)
    }

    @Test func notifyutilStatePrintsNameAndValue() {
        let name = SimulatorSettings.slowAnimationsNotification
        #expect(SimulatorGuest.notificationState(fromNotifyutil: "\(name) 1\n", name: name) == 1)
        #expect(SimulatorGuest.notificationState(fromNotifyutil: "\(name) 0\n", name: name) == 0)
        #expect(SimulatorGuest.notificationState(fromNotifyutil: "\(name) 18446744073709551615", name: name) == UInt64.max)
        #expect(SimulatorGuest.notificationState(fromNotifyutil: "other 1\n", name: name) == nil)
        #expect(SimulatorGuest.notificationState(fromNotifyutil: "", name: name) == nil)
        #expect(SimulatorGuest.notificationState(fromNotifyutil: "\(name) off", name: name) == nil)
    }

    @Test func defaultsBooleans() {
        #expect(SimulatorGuest.bool(fromDefaults: "1\n") == true)
        #expect(SimulatorGuest.bool(fromDefaults: "0") == false)
        #expect(SimulatorGuest.bool(fromDefaults: "maybe") == nil)
    }

    @Test func audioRoutes() {
        #expect(SimulatorSettings.audioRoute(fromUID: TSBAudioSystemDefaultUID) == .system)
        #expect(SimulatorSettings.audioRoute(fromUID: "BuiltInSpeakerDevice") == .device(uid: "BuiltInSpeakerDevice"))
    }

    @Test func unsupportedSettingsSayWhy() {
        for setting: DeviceSetting in [.voiceOver(true), .colorFilter(.grayscale)] {
            #expect(SimulatorSettings.unsupportedReason(for: setting) != nil)
        }
        #expect(SimulatorSettings.unsupportedReason(for: .reduceMotion(true)) == nil)
        // The volume is the simulator's own: see SimulatorVolumeTests.
        #expect(SimulatorSettings.unsupportedReason(for: .volume(0)) == nil)
    }

    @Test func coreDeviceReportsClearOrTintedGlassAndLargerTextSizes() throws {
        let data = Data(#"{"textSize":"Accessibility Extra Large","lookAndFeel":"Tinted Liquid Glass","supportedLooksAndFeels":["Clear Liquid Glass","Tinted Liquid Glass"]}"#.utf8)
        let appearance = try JSONDecoder().decode(SimulatorAppearance.Values.self, from: data)
        #expect(appearance.contentSize == .accessibilityExtraLarge)
        #expect(appearance.liquidGlass?.value == 1)
        #expect(appearance.liquidGlass?.control == .clearOrTinted)
    }

    @Test func coreDeviceReportsOpacityAndLeavesUnreportedGlassUnavailable() throws {
        let decoder = JSONDecoder()
        let opacity = try decoder.decode(SimulatorAppearance.Values.self, from: Data(#"{"liquidGlassOpacity":0.7}"#.utf8))
        #expect(opacity.liquidGlass?.value == 0.7)
        #expect(opacity.liquidGlass?.control == .opacity)
        let unsupported = try decoder.decode(SimulatorAppearance.Values.self, from: Data(#"{"lookAndFeel":"Liquid Glass"}"#.utf8))
        #expect(unsupported.liquidGlass == nil)
    }

    @Test func coreDeviceSetsTintedGlassAndVerifiesTheRuntimeAppliedIt() async throws {
        let simulator = SimulatorGuest(simctl: Simctl(developerDirectory: URL(filePath: "/Developer")), udid: "test-simulator")
        let commands = AppearanceCommands(outputs: [
            #"{"result":{"lookAndFeel":"Clear Liquid Glass","supportedLooksAndFeels":["Clear Liquid Glass","Tinted Liquid Glass"]}}"#,
            "",
            #"{"result":{"lookAndFeel":"Tinted Liquid Glass","supportedLooksAndFeels":["Clear Liquid Glass","Tinted Liquid Glass"]}}"#,
        ])
        let appearance = SimulatorAppearance(guest: simulator, runProcess: { _, arguments, _, _ in
            try await commands.run(arguments)
        })
        try await appearance.setLiquidGlass(1)
        let arguments = await commands.arguments
        #expect(arguments.count == 3)
        #expect(Array(arguments[1].prefix(6)) == ["devicectl", "device", "settings", "appearance", "--look-and-feel", "tinted"])
        #expect(arguments.allSatisfy { $0.contains("test-simulator") })
    }

    @Test func coreDeviceRejectsAnOpacityChangeThatTheRuntimeDidNotApply() async {
        let simulator = SimulatorGuest(simctl: Simctl(developerDirectory: URL(filePath: "/Developer")), udid: "test-simulator")
        let unchanged = #"{"result":{"liquidGlassOpacity":0.5}}"#
        let commands = AppearanceCommands(outputs: [unchanged, "", unchanged])
        let appearance = SimulatorAppearance(guest: simulator, runProcess: { _, arguments, _, _ in
            try await commands.run(arguments)
        })
        await #expect(throws: DeviceError.self) { try await appearance.setLiquidGlass(0.7) }
        let arguments = await commands.arguments
        #expect(arguments.count == 3)
        #expect(Array(arguments[1].prefix(6)) == ["devicectl", "device", "settings", "appearance", "--liquid-glass-opacity", "0.7"])
    }

    @Test func coreDeviceEnablesLargerSizesOnlyForAnAccessibilitySize() async throws {
        let simulator = SimulatorGuest(simctl: Simctl(developerDirectory: URL(filePath: "/Developer")), udid: "test-simulator")
        let commands = AppearanceCommands(outputs: ["", ""])
        let appearance = SimulatorAppearance(guest: simulator, runProcess: { _, arguments, _, _ in
            try await commands.run(arguments)
        })
        try await appearance.setContentSize(.accessibilityExtraExtraExtraLarge)
        try await appearance.setContentSize(.small)
        let arguments = await commands.arguments
        #expect(Array(arguments[0].prefix(8)) == ["devicectl", "device", "settings", "appearance", "--text-size",
                                                  "accessibility-extra-extra-extra-large", "--larger-accessibility-sizes", "on"])
        #expect(!arguments[1].contains("--larger-accessibility-sizes"))
    }

    private actor AppearanceCommands {
        private var outputs: [String]
        private(set) var arguments: [[String]] = []

        init(outputs: [String]) { self.outputs = outputs }

        func run(_ arguments: [String]) throws -> ProcessOutput {
            self.arguments.append(arguments)
            guard !outputs.isEmpty else { throw DeviceError.operationFailed("Unexpected appearance command.") }
            return ProcessOutput(status: 0, standardOutput: outputs.removeFirst(), standardError: "")
        }
    }
}

struct SimulatedLocationTests {
    @Test func argumentUsesDotsWhateverTheLocale() {
        #expect(SimulatorLocation.argument(GeoLocation(latitude: 10.5, longitude: -122.25)) == "10.5000000,-122.2500000")
    }

    @Test func invalidLocationsAreRejected() {
        #expect(throws: DeviceError.self) { try SimulatorLocation.validate(GeoLocation(latitude: 91, longitude: 0)) }
    }

    @Test func routeInterpolatesByDistanceThenStops() throws {
        let a = GeoLocation(latitude: 0, longitude: 0)
        let b = GeoLocation(latitude: 0, longitude: 0.01)
        let leg = LocationRoute.distance(a, b)
        #expect(abs(leg - 1112) < 5)  // about 1.11 km per 0.01° at the equator
        let start = Date(timeIntervalSince1970: 0)
        let route = LocationRoute(waypoints: [a, b], speed: leg / 10, start: start)
        let halfway = try #require(route.position(at: start.addingTimeInterval(5)))
        #expect(abs(halfway.longitude - 0.005) < 0.000_01)
        #expect(route.position(at: start.addingTimeInterval(60)) == b)
        #expect(route.position(at: start.addingTimeInterval(-5)) == a)
    }

    @Test func storeRemembersPerDeviceInMemoryWithoutABootTime() {
        let store = SimulatedLocations(store: SimulatorBootState(directory: temporaryDirectory()))
        store.set(.fixed(GeoLocation(latitude: 1, longitude: 2)), for: "A", bootTime: nil)
        #expect(store.location(for: "A", bootTime: nil) == GeoLocation(latitude: 1, longitude: 2))
        #expect(store.location(for: "B", bootTime: nil) == nil)
        store.set(nil, for: "A", bootTime: nil)
        #expect(store.location(for: "A", bootTime: nil) == nil)
    }

    @Test func aNewProcessSeesTheLocationAnotherSetForTheSameBootOnly() {
        let directory = temporaryDirectory()
        // Two stores on one folder stand for two processes.
        let first = SimulatedLocations(store: SimulatorBootState(directory: directory))
        let second = SimulatedLocations(store: SimulatorBootState(directory: directory))
        first.set(.fixed(GeoLocation(latitude: 10.78, longitude: 106.7)), for: "A", bootTime: "100")
        #expect(second.location(for: "A", bootTime: "100") == GeoLocation(latitude: 10.78, longitude: 106.7))
        #expect(second.location(for: "A", bootTime: "200") == nil)  // rebooted since
        let route = LocationRoute(waypoints: [GeoLocation(latitude: 0, longitude: 0), GeoLocation(latitude: 0, longitude: 1)], speed: 5, start: Date())
        first.set(.route(route), for: "A", bootTime: "100")
        #expect(second.entry(for: "A", bootTime: "100") == .route(route))
    }
}

struct SimulatorBootStateTests {
    @Test func aRecordSurvivesANewStoreAndIsForgottenOnReboot() {
        let directory = temporaryDirectory()
        let here = GeoLocation(latitude: 1, longitude: 1)
        SimulatorBootState(directory: directory).update(udid: "A", bootTime: "1") { $0.location = .fixed(here) }
        #expect(SimulatorBootState(directory: directory).record(udid: "A", bootTime: "1")?.location == .fixed(here))
        #expect(SimulatorBootState(directory: directory).record(udid: "A", bootTime: "2") == nil)
        SimulatorBootState(directory: directory).update(udid: "A", bootTime: "2") { _ in }
        #expect(SimulatorBootState(directory: directory).record(udid: "A", bootTime: "2")?.location == nil)
        SimulatorBootState(directory: directory).forget("A")
        #expect(SimulatorBootState(directory: directory).record(udid: "A", bootTime: "2") == nil)
    }

    @Test func bootTimeIsFoundAnywhereInTheBootstrapPlist() throws {
        let data = temporaryDirectory()
        let run = data.appending(path: "var/run", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: run, withIntermediateDirectories: true)
        let plist: [String: Any] = ["Jobs": [["EnvironmentVariables": ["SIMULATOR_BOOT_TIME": "1796305843"]]]]
        try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0).write(to: run.appending(path: "launchd_bootstrap.plist"))
        #expect(SimulatorBootState.bootTime(dataPath: data.path) == "1796305843")
        #expect(SimulatorBootState.bootTime(dataPath: data.appending(path: "missing").path) == nil)
    }

    @Test func aLinkedDeviceSetKeepsTheBootTimeButLinksInsideItAreRefused() throws {
        let folder = temporaryDirectory()
        let manager = FileManager.default
        defer { try? manager.removeItem(at: folder) }
        let actual = folder.appending(path: "storage/Devices", directoryHint: .isDirectory)
        let link = folder.appending(path: "CoreSimulator")
        let id = UUID().uuidString
        let device = actual.appending(path: id, directoryHint: .isDirectory)
        let run = device.appending(path: "data/var/run", directoryHint: .isDirectory)
        try manager.createDirectory(at: run, withIntermediateDirectories: true)
        try manager.createSymbolicLink(at: link, withDestinationURL: actual.deletingLastPathComponent())
        let plist = ["SIMULATOR_BOOT_TIME": "1796305843"]
        try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0)
            .write(to: run.appending(path: "launchd_bootstrap.plist"))
        let data = link.appending(path: "Devices/\(id)/data")
        #expect(SimulatorBootState.bootTime(dataPath: data.path) == "1796305843")
        #expect(SimulatorSharedCache.bootDate(dataPath: data.path) != nil)
        let audio = run.appending(path: "simulatoraudio/audiosettings.plist")
        try manager.createDirectory(at: audio.deletingLastPathComponent(), withIntermediateDirectories: true)
        try PropertyListSerialization.data(fromPropertyList: ["sim_volume": 60], format: .binary, options: 0).write(to: audio)
        let settings = SimulatorVolume.settingsFile(dataPath: data.path)
        #expect(SimulatorVolume.level(settingsFile: settings) == 0.6)

        let other = actual.appending(path: UUID().uuidString)
        try manager.createSymbolicLink(at: other, withDestinationURL: device)
        #expect(SimulatorBootState.bootTime(dataPath: other.appending(path: "data").path) == nil)
        let original = device.appending(path: "original")
        try manager.moveItem(at: device.appending(path: "data"), to: original)
        try manager.createSymbolicLink(at: device.appending(path: "data"), withDestinationURL: original)
        #expect(SimulatorBootState.bootTime(dataPath: data.path) == nil)
        #expect(SimulatorSharedCache.bootDate(dataPath: data.path) == nil)
        #expect(SimulatorVolume.level(settingsFile: settings) == nil)
        #expect(SimulatorVolume.level(settingsFile: SimulatorVolume.settingsFile(dataPath: data.path)) == nil)
    }

    @Test func onlyBoundedRegularFilesCanDescribeABoot() throws {
        let folder = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: folder) }
        let run = folder.appending(path: "var/run", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: run, withIntermediateDirectories: true)
        let file = run.appending(path: "launchd_bootstrap.plist")
        let original = folder.appending(path: "source.plist")
        let plist = ["SIMULATOR_BOOT_TIME": "1796305843"]
        try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0).write(to: original)
        try FileManager.default.createSymbolicLink(at: file, withDestinationURL: original)
        #expect(SimulatorBootState.bootTime(dataPath: folder.path) == nil)
        #expect(SimulatorSharedCache.bootDate(dataPath: folder.path) == nil)
        try FileManager.default.removeItem(at: file)
        try FileManager.default.copyItem(at: original, to: file)
        let link = folder.appending(path: "alias")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: run)
        #expect(SimulatorStateFile.contents(of: link.appending(path: file.lastPathComponent)) == nil)
        #expect(SimulatorStateFile.contents(of: run) == nil)
        let handle = try FileHandle(forWritingTo: file)
        try handle.truncate(atOffset: UInt64(SimulatorStateFile.maximumSize + 1))
        try handle.close()
        #expect(SimulatorStateFile.contents(of: file) == nil)
        #expect(SimulatorSharedCache.bootDate(dataPath: folder.path) == nil)
    }
}

func temporaryDirectory() -> URL {
    let url = FileManager.default.temporaryDirectory.appending(path: "tether-tests-\(UUID().uuidString)", directoryHint: .isDirectory)
    try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}
