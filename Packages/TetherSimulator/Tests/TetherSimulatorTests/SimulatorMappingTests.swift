import CoreGraphics
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

struct StateAndPlatformTests {
    @Test(arguments: [
        (UInt(0), DeviceState.unavailable),
        (1, .shutdown),
        (2, .booting),
        (3, .booted),
        (4, .shuttingDown),
        (99, .unavailable),
    ])
    func state(raw: UInt, expected: DeviceState) {
        #expect(SimulatorMapping.state(raw: raw) == expected)
    }

    @Test func iPhoneRuntimeIsIOS() {
        let platform = SimulatorMapping.platform(
            runtimeIdentifier: "com.apple.CoreSimulator.SimRuntime.iOS-26-3", platformIdentifier: "com.apple.platform.iphonesimulator",
            productFamily: "iPhone")
        #expect(platform == .iOS)
    }

    @Test func iPadOnIOSRuntimeIsIPadOS() {
        let platform = SimulatorMapping.platform(
            runtimeIdentifier: "com.apple.CoreSimulator.SimRuntime.iOS-26-3", platformIdentifier: nil, productFamily: "iPad")
        #expect(platform == .iPadOS)
    }

    @Test(arguments: [
        ("com.apple.CoreSimulator.SimRuntime.watchOS-10-2", "Apple Watch", DevicePlatform.watchOS),
        ("com.apple.CoreSimulator.SimRuntime.tvOS-18-0", "Apple TV", .tvOS),
        ("com.apple.CoreSimulator.SimRuntime.xrOS-2-0", "Apple Vision", .visionOS),
    ])
    func otherPlatforms(runtime: String, family: String, expected: DevicePlatform) {
        #expect(SimulatorMapping.platform(runtimeIdentifier: runtime, platformIdentifier: nil, productFamily: family) == expected)
    }

    @Test func unknownRuntimeHasNoPlatform() {
        #expect(SimulatorMapping.platform(runtimeIdentifier: "com.example.Runtime-1", platformIdentifier: nil, productFamily: nil) == nil)
    }

    @Test(arguments: [
        ("com.apple.CoreSimulator.SimRuntime.iOS-26-3", "26.3"),
        ("com.apple.CoreSimulator.SimRuntime.iOS-18-6", "18.6"),
        ("com.apple.CoreSimulator.SimRuntime.watchOS-10-0", "10.0"),
    ])
    func osVersion(identifier: String, expected: String) {
        #expect(SimulatorMapping.osVersion(fromRuntimeIdentifier: identifier) == expected)
    }

    @Test func osVersionRejectsUnparseableIdentifiers() {
        #expect(SimulatorMapping.osVersion(fromRuntimeIdentifier: nil) == nil)
        #expect(SimulatorMapping.osVersion(fromRuntimeIdentifier: "com.apple.CoreSimulator.SimRuntime.iOS") == nil)
        #expect(SimulatorMapping.osVersion(fromRuntimeIdentifier: "com.apple.CoreSimulator.SimRuntime.iOS-beta") == nil)
    }

    @Test func displayScale() {
        #expect(SimulatorMapping.displayScale(reported: 3, pixelWidth: 640) == 3)
        #expect(SimulatorMapping.displayScale(reported: 0, pixelWidth: 1206) == 3)
        #expect(SimulatorMapping.displayScale(reported: 0, pixelWidth: 750) == 2)
    }
}

struct DescriptorTests {
    static func record(
        udid: String = "00000000-0000-0000-0000-00000000C001", name: String = "iPhone 17", state: UInt = 3, available: Bool = true,
        runtime: String? = "com.apple.CoreSimulator.SimRuntime.iOS-26-3", version: String? = "26.3.1", family: String? = "iPhone",
        model: String? = "iPhone18,3"
    ) -> SimulatorRecord {
        SimulatorRecord(
            udid: udid, name: name, state: state, isAvailable: available, runtimeIdentifier: runtime, runtimeVersion: version,
            runtimePlatformIdentifier: "com.apple.platform.iphonesimulator", deviceTypeIdentifier: "com.apple.CoreSimulator.SimDeviceType.iPhone-17",
            deviceTypeName: name, productFamily: family, modelIdentifier: model, mainScreenScale: 3)
    }

    @Test func descriptorCarriesEveryField() throws {
        let descriptor = try #require(SimulatorMapping.descriptor(for: Self.record()))
        #expect(descriptor.id == DeviceID("00000000-0000-0000-0000-00000000C001"))
        #expect(descriptor.name == "iPhone 17")
        #expect(descriptor.kind == .simulator)
        #expect(descriptor.platform == .iOS)
        #expect(descriptor.osVersion == "26.3.1")
        #expect(descriptor.modelName == "iPhone 17")
        #expect(descriptor.modelIdentifier == "iPhone18,3")
        #expect(descriptor.state == .booted)
        #expect(descriptor.backendID == "simulator")
    }

    @Test func factsComeFromTheDeviceTypeAndItsRuntime() throws {
        var record = Self.record()
        let bare = try #require(SimulatorMapping.descriptor(for: record)?.facts)
        #expect(bare.deviceType == "com.apple.CoreSimulator.SimDeviceType.iPhone-17")
        // Nothing was read of its screens, the runtime or this Mac's graphics.
        #expect(bare.form == nil)
        #expect(bare.architectures.isEmpty && !bare.metal && bare.renderer == nil)
        record.runtimeArchitectures = ["arm64"]
        record.integratedScreenCount = 1
        record.hasMetal = true
        record.state = 1
        let read = try #require(SimulatorMapping.descriptor(for: record)?.facts)
        #expect(read.architectures == ["arm64"] && read.metal && read.form == .phone)
    }

    @Test(arguments: [
        ("iPhone", 1, DeviceFacts.Form.phone), ("iPhone", 2, .foldable), ("iPad", 1, .tablet),
        ("Apple Watch", 1, .watch), ("Apple TV", 0, .tv), ("Apple Vision", 0, .headset),
    ] as [(String, UInt, DeviceFacts.Form)])
    func formFollowsTheProductFamily(family: String, screens: UInt, form: DeviceFacts.Form) {
        #expect(SimulatorMapping.form(productFamily: family, integratedScreens: screens) == form)
    }

    @Test func anUnknownFamilyHasNoForm() {
        #expect(SimulatorMapping.form(productFamily: nil, integratedScreens: 1) == nil)
        #expect(SimulatorMapping.form(productFamily: "iPhone", integratedScreens: 0) == nil)
        #expect(SimulatorMapping.form(productFamily: "Apple Toaster", integratedScreens: 2) == nil)
    }

    @Test func announcedFeaturesSurviveBootAndExcludeLiveOnlyServices() throws {
        let stopped = try #require(SimulatorMapping.descriptor(for: Self.record(state: 1))?.inventoryCapabilities)
        #expect(stopped.isSuperset(of: [.uiTree, .apps, .settings, .logs, .location]))
        #expect(stopped.isDisjoint(with: [.display, .keyboard, .rotation, .touch, .multiTouch, .foldable]))
        for state in [UInt(2), 3, 4] {
            #expect(SimulatorMapping.descriptor(for: Self.record(state: state))?.inventoryCapabilities == stopped)
        }
        let tv = Self.record(runtime: "com.apple.CoreSimulator.SimRuntime.tvOS-26-3", family: "Apple TV")
        let tvFeatures = try #require(SimulatorMapping.descriptor(for: tv)?.inventoryCapabilities)
        #expect(!tvFeatures.contains(.location))
        #expect(tvFeatures.contains(.logs))
    }

    @Test func aTemporarySimulatorSaysSo() throws {
        var record = Self.record()
        #expect(try #require(SimulatorMapping.descriptor(for: record)).isTemporary == false)
        record.isTemporary = true
        #expect(try #require(SimulatorMapping.descriptor(for: record)).isTemporary)
        // Shut down or running, it is still temporary.
        record.state = 1
        #expect(try #require(SimulatorMapping.descriptor(for: record)).isTemporary)
    }

    @Test func unavailableSimulatorsAreDropped() {
        #expect(SimulatorMapping.descriptor(for: Self.record(available: false)) == nil)
    }

    @Test func versionFallsBackToTheRuntimeIdentifier() throws {
        let descriptor = try #require(SimulatorMapping.descriptor(for: Self.record(version: nil)))
        #expect(descriptor.osVersion == "26.3")
    }

    @Test func emptyModelIdentifierBecomesNil() throws {
        let descriptor = try #require(SimulatorMapping.descriptor(for: Self.record(model: "")))
        #expect(descriptor.modelIdentifier == nil)
    }

    @Test func descriptorsSortByNameThenNewestOS() {
        let records = [
            Self.record(udid: "B", name: "iPhone 16", version: "18.6"),
            Self.record(udid: "A", name: "iPhone 16", version: "26.3.1"),
            Self.record(udid: "C", name: "iPad (A16)", family: "iPad"),
            Self.record(udid: "D", name: "iPhone 9", available: false),
        ]
        let descriptors = SimulatorMapping.descriptors(for: records)
        #expect(descriptors.map(\.id.rawValue) == ["C", "A", "B"])
        #expect(descriptors.first?.platform == .iPadOS)
    }
}

struct CoordinateTests {
    let screen = CGSize(width: 402, height: 874)

    @Test func pointsBecomeFractionsFromTheTopLeft() {
        #expect(SimulatorMapping.ratio(for: .zero, in: screen) == .zero)
        #expect(SimulatorMapping.ratio(for: CGPoint(x: 201, y: 437), in: screen) == CGPoint(x: 0.5, y: 0.5))
        #expect(SimulatorMapping.ratio(for: CGPoint(x: 402, y: 874), in: screen) == CGPoint(x: 1, y: 1))
    }

    @Test func pointsOutsideTheScreenAreClamped() {
        #expect(SimulatorMapping.ratio(for: CGPoint(x: -20, y: 1000), in: screen) == CGPoint(x: 0, y: 1))
    }

    @Test func emptyScreenGivesOrigin() {
        #expect(SimulatorMapping.ratio(for: CGPoint(x: 10, y: 10), in: .zero) == .zero)
    }

    @Test func cancelledTouchLiftsTheFinger() {
        #expect(SimulatorMapping.touchPhase(.began) == .began)
        #expect(SimulatorMapping.touchPhase(.moved) == .moved)
        #expect(SimulatorMapping.touchPhase(.ended) == .ended)
        #expect(SimulatorMapping.touchPhase(.cancelled) == .ended)
    }
}

struct AccessibilityMappingTests {
    @Test(arguments: [("AXButton", "Button"), ("AXStaticText", "StaticText"), ("Custom", "Custom")])
    func roleDropsTheAXPrefix(raw: String, expected: String) {
        #expect(SimulatorMapping.role(fromAX: raw) == expected)
    }

    @Test func missingRoleIsUnknown() {
        #expect(SimulatorMapping.role(fromAX: nil) == "Unknown")
        #expect(SimulatorMapping.role(fromAX: "") == "Unknown")
    }

    @Test func traitsComeFromSubroleAndSelection() {
        #expect(SimulatorMapping.traits(subrole: "AXSearchField", selected: true) == ["searchField", "selected"])
        #expect(SimulatorMapping.traits(subrole: nil, selected: false).isEmpty)
        #expect(SimulatorMapping.traits(subrole: nil, selected: false, focused: true) == ["focused"])
    }

    @Test func focusedFieldTraitsRequireCompleteTextAndNeverTrustTheSubroleAlone() {
        func traits(_ subrole: String?, focused: Bool = true, verified: Bool = true) -> [String] {
            SimulatorMapping.traits(subrole: subrole, selected: false, focused: focused, verifiedFieldText: verified)
        }
        #expect(traits(nil) == ["focused", "nonSecure"])
        #expect(traits("AXSearchField") == ["searchField", "focused", "nonSecure"])
        #expect(traits("AXSecureTextField") == ["secureTextField", "focused", "secure"])
        #expect(traits(nil, focused: false).isEmpty)
        #expect(traits(nil, verified: false) == ["focused"])
        #expect(traits("AXNonSecure", verified: false) == ["focused"])
        #expect(traits("AXFocused", focused: false).isEmpty)
        #expect(!traits("AXUnknown").contains("nonSecure"))
    }

    @Test func aFieldIsNamedByItsPlaceholderAndHoldsOnlyWhatWasTyped() {
        // Empty: the translator repeats the placeholder as the value.
        let empty = SimulatorMapping.fieldText(label: nil, value: "Confirm password", placeholder: "Confirm password")
        #expect(empty.label == "Confirm password" && empty.value == nil)
        // Filled: the name stays, the value is the text (dots for a secure field).
        let filled = SimulatorMapping.fieldText(label: nil, value: "••••••••", placeholder: "Confirm password")
        #expect(filled.label == "Confirm password" && filled.value == "••••••••")
        // A field with a label of its own keeps it.
        let labelled = SimulatorMapping.fieldText(label: "Email", value: "name@example.com", placeholder: "you@example.com")
        #expect(labelled.label == "Email" && labelled.value == "name@example.com")
        // Without a placeholder nothing changes.
        let plain = SimulatorMapping.fieldText(label: nil, value: "Hello", placeholder: nil)
        #expect(plain.label == nil && plain.value == "Hello")
    }
}

struct AppParsingTests {
    @Test func appInfoPrefersTheDisplayName() {
        let app = SimulatorMapping.appInfo(
            bundleID: "com.apple.Preferences",
            properties: ["CFBundleDisplayName": "Settings", "CFBundleName": "Preferences", "CFBundleShortVersionString": "1.0", "ApplicationType": "System"])
        #expect(app == AppInfo(bundleID: "com.apple.Preferences", name: "Settings", version: "1.0", isSystemApp: true))
    }

    @Test func appInfoFallsBackThroughNames() {
        #expect(SimulatorMapping.appInfo(bundleID: "a.b", properties: ["CFBundleName": "B"]).name == "B")
        #expect(SimulatorMapping.appInfo(bundleID: "a.b", properties: ["CFBundleExecutable": "Exe"]).name == "Exe")
        #expect(SimulatorMapping.appInfo(bundleID: "a.b", properties: [:]).name == "a.b")
    }

    @Test func userAndHiddenApps() {
        #expect(!SimulatorMapping.appInfo(bundleID: "com.example.app", properties: ["ApplicationType": "User"]).isSystemApp)
        #expect(SimulatorMapping.appInfo(bundleID: "com.apple.thing", properties: ["ApplicationType": "Hidden"]).isSystemApp)
        #expect(SimulatorMapping.appInfo(bundleID: "com.apple.thing", properties: [:]).isSystemApp)
    }

    @Test func appInfosAreSortedByName() {
        let apps = SimulatorMapping.appInfos(from: [
            "b": ["CFBundleDisplayName": "Zebra"], "a": ["CFBundleDisplayName": "apple"], "c": ["CFBundleDisplayName": "Mango"],
        ])
        #expect(apps.map(\.name) == ["apple", "Mango", "Zebra"])
    }

    @Test func logWatchRequiresOneExactBundleAndAValidListing() throws {
        let list = "PID\tStatus\tLabel\n42\t0\tUIKitApplication:org.notes[123]\n-\t0\tUIKitApplication:org.other[42]"
        #expect(try SimulatorMapping.appProcessID(bundleID: "org.notes", fromLaunchctlList: list) == 42)
        #expect(try SimulatorMapping.appProcessID(bundleID: "org.other", fromLaunchctlList: list) == nil)
        for invalid in ["", "unavailable", list + "\n43\t0\tUIKitApplication:org.notes[456]"] {
            #expect(throws: DeviceError.self) { try SimulatorMapping.appProcessID(bundleID: "org.notes", fromLaunchctlList: invalid) }
        }
    }

    @Test func runningAppsFromLaunchctl() {
        let output = """
            PID\tStatus\tLabel
            11882\t0\tUIKitApplication:com.apple.mobilesafari[5493][rb-legacy]
            -\t0\tUIKitApplication:com.apple.Maps[1a2b][rb-legacy]
            5252\t0\tUIKitApplication:com.apple.Preferences[ad1d][rb-legacy]
            2718\t0\tcom.apple.SpringBoard
            """
        #expect(SimulatorMapping.runningApps(fromLaunchctlList: output) == [11882: "com.apple.mobilesafari", 5252: "com.apple.Preferences"])
    }

    @Test func runningBundleIDsAreListedOnceInOrderWithoutSystemJobs() {
        let output = """
            PID\tStatus\tLabel
            11882\t0\tUIKitApplication:com.apple.mobilesafari[5493][rb-legacy]
            -\t0\tUIKitApplication:com.apple.Maps[1a2b][rb-legacy]
            5252\t0\tUIKitApplication:com.apple.Preferences[ad1d][rb-legacy]
            5300\t0\tUIKitApplication:com.apple.Preferences[ad1e][rb-legacy]
            2718\t0\tcom.apple.SpringBoard
            """
        #expect(SimulatorMapping.runningBundleIDs(fromLaunchctlList: output) == ["com.apple.Preferences", "com.apple.mobilesafari"])
        #expect(SimulatorMapping.runningBundleIDs(fromLaunchctlList: "").isEmpty)
    }

    @Test func bundleIDFromJobLabel() {
        #expect(SimulatorMapping.bundleID(fromJobLabel: "UIKitApplication:com.example.app[0f3c][rb-legacy]") == "com.example.app")
        #expect(SimulatorMapping.bundleID(fromJobLabel: "UIKitApplication:com.example.app") == "com.example.app")
        #expect(SimulatorMapping.bundleID(fromJobLabel: "UIKitApplication:[0f3c]") == nil)
        #expect(SimulatorMapping.bundleID(fromJobLabel: "com.apple.SpringBoard") == nil)
    }

    @Test func processIDFromLaunchOutput() {
        #expect(SimulatorMapping.processID(fromLaunchOutput: "com.apple.Preferences: 5252\n") == 5252)
        #expect(SimulatorMapping.processID(fromLaunchOutput: "") == nil)
        #expect(SimulatorMapping.processID(fromLaunchOutput: "something went wrong") == nil)
    }

    @Test func launchEnvironmentIsPrefixed() {
        #expect(SimulatorMapping.launchEnvironment(["DEBUG": "1"]) == ["SIMCTL_CHILD_DEBUG": "1"])
    }
}
