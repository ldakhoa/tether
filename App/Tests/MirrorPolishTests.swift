import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

// MARK: Shortcuts

/// The Device menu's Android items and every menu shortcut Tether sets.
struct MenuShortcutTests {
    /// What tells two shortcuts apart.
    private static func key(_ shortcut: KeyboardShortcut) -> String {
        "\(shortcut.key.character.unicodeScalars.map { String($0.value) }.joined(separator: "+"))/\(shortcut.modifiers.rawValue)"
    }

    /// The items macOS puts in a SwiftUI app's menus, with their shortcuts.
    private static let systemShortcuts: [(String, KeyboardShortcut)] = [
        ("Settings…", KeyboardShortcut(",", modifiers: .command)),
        ("Hide Tether", KeyboardShortcut("h", modifiers: .command)),
        ("Hide Others", KeyboardShortcut("h", modifiers: [.command, .option])),
        ("Quit Tether", KeyboardShortcut("q", modifiers: .command)),
        ("Close", KeyboardShortcut("w", modifiers: .command)),
        ("Undo", KeyboardShortcut("z", modifiers: .command)),
        ("Redo", KeyboardShortcut("z", modifiers: [.command, .shift])),
        ("Cut", KeyboardShortcut("x", modifiers: .command)),
        ("Copy", KeyboardShortcut("c", modifiers: .command)),
        ("Paste", KeyboardShortcut("v", modifiers: .command)),
        ("Paste and Match Style", KeyboardShortcut("v", modifiers: [.command, .option, .shift])),
        ("Select All", KeyboardShortcut("a", modifiers: .command)),
        ("Show Spelling and Grammar", KeyboardShortcut(":", modifiers: .command)),
        ("Check Document Now", KeyboardShortcut(";", modifiers: .command)),
        ("Emoji & Symbols", KeyboardShortcut(" ", modifiers: [.command, .control])),
        ("Show Sidebar", KeyboardShortcut("s", modifiers: [.command, .control])),
        ("Show Toolbar", KeyboardShortcut("t", modifiers: [.command, .option])),
        ("Enter Full Screen", KeyboardShortcut("f", modifiers: [.command, .control])),
        ("Minimize", KeyboardShortcut("m", modifiers: .command)),
        ("Tether Help", KeyboardShortcut("?", modifiers: .command)),
    ]

    /// Every shortcut in the menus while the key window shows a device on `platform`.
    private static func shortcuts(for platform: DevicePlatform?) -> [(String, KeyboardShortcut)] {
        let own = MenuShortcut.allCases.filter { $0.isShown(for: platform) }.map { ("\($0)", $0.shortcut) }
        let tabs = InspectorTab.allCases.indices.compactMap { index in
            InspectorShortcut.tab(at: index).map { ("inspector tab \(index + 1)", $0) }
        }
        return own + tabs + systemShortcuts
    }

    @Test(arguments: [DevicePlatform?.none] + DevicePlatform.allCases.map(Optional.some))
    func noTwoMenuItemsShareAShortcut(platform: DevicePlatform?) {
        var seen: [String: String] = [:]
        for (title, shortcut) in Self.shortcuts(for: platform) {
            let key = Self.key(shortcut)
            #expect(seen[key] == nil, "\(title) has the shortcut of \(seen[key] ?? "")")
            seen[key] = title
        }
    }

    @Test func androidHasBackRecentsAssistantAndPower() {
        let android = Set(MenuShortcut.allCases.filter { $0.isShown(for: .android) })
        #expect(android.isSuperset(of: [.home, .back, .recents, .assistant, .power, .volumeUp, .volumeDown]))
        #expect(android.isDisjoint(with: [.appSwitcher, .siri, .lock]))
        for platform in [DevicePlatform.iOS, .iPadOS, .watchOS] {
            let shown = Set(MenuShortcut.allCases.filter { $0.isShown(for: platform) })
            #expect(shown.isSuperset(of: [.appSwitcher, .siri, .lock]))
            #expect(shown.isDisjoint(with: [.back, .recents, .assistant, .power]))
        }
    }

    @Test func androidItemsTakeTheKeysOfTheButtonsTheyStandFor() {
        #expect(MenuShortcut.back.shortcut == KeyboardShortcut("[", modifiers: .command))
        #expect(MenuShortcut.recents.shortcut == MenuShortcut.appSwitcher.shortcut)
        #expect(MenuShortcut.assistant.shortcut == MenuShortcut.siri.shortcut)
        #expect(MenuShortcut.power.shortcut == MenuShortcut.lock.shortcut)
        // ⌘[ is not taken by anything else, on any device.
        let back = Self.key(MenuShortcut.back.shortcut)
        for platform in [DevicePlatform?.none] + DevicePlatform.allCases.map(Optional.some) {
            let others = Self.shortcuts(for: platform).filter { $0.0 != "back" }
            #expect(!others.contains { Self.key($0.1) == back })
        }
    }
}

// MARK: Mirror input

/// A mirror connected to a fake device, for what reaches the session.
@MainActor
private func connectedMirror(_ device: DeviceDescriptor) async throws -> (MirrorModel, FakeSession) {
    let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
    _ = await registry.refresh()
    let mirror = MirrorModel(device: device, registry: registry)
    mirror.connect()
    for _ in 0..<200 where mirror.phase != .live {
        try await Task.sleep(for: .milliseconds(10))
    }
    #expect(mirror.phase == .live)
    let session = try #require(try await registry.session(for: device.id) as? FakeSession)
    return (mirror, session)
}

/// Waits until the session has recorded `count` events of interest.
private func events(of session: FakeSession, count: Int, where include: (FakeSession.Event) -> Bool) async throws -> [FakeSession.Event] {
    for _ in 0..<300 {
        let matching = session.events.filter(include)
        if matching.count >= count { return matching }
        try await Task.sleep(for: .milliseconds(10))
    }
    return session.events.filter(include)
}

private func isButton(_ event: FakeSession.Event) -> Bool {
    switch event {
    case .button, .heldButton, .systemBack: true
    default: false
    }
}

@MainActor
struct AndroidMenuDeliveryTests {
    private let emulator = DeviceDescriptor(
        id: "EMU", name: "Pixel", kind: .emulator, platform: .android, osVersion: "15", modelName: "Pixel 9",
        state: .booted, backendID: "fake")

    @Test func backRecentsAssistantAndPowerReachTheEmulator() async throws {
        let (mirror, session) = try await connectedMirror(emulator)
        #expect(mirror.canGoBack)
        mirror.back()
        mirror.press(.appSwitcher)
        mirror.press(.siri)
        mirror.press(.lock)
        let sent = try await events(of: session, count: 4, where: isButton)
        #expect(sent == [.systemBack, .button(.appSwitcher), .button(.siri), .button(.lock)])
    }

    @Test func iPhoneHasNoSystemBack() async throws {
        let phone = DeviceDescriptor(
            id: "PHONE", name: "iPhone", kind: .simulator, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17",
            state: .booted, backendID: "fake")
        let (mirror, session) = try await connectedMirror(phone)
        #expect(!mirror.canGoBack)
        mirror.back()
        try await Task.sleep(for: .milliseconds(100))
        #expect(!session.events.contains(.systemBack))
    }
}

@MainActor
struct MirrorAppInstallTests {
    @Test(arguments: [DevicePlatform.iOS, .android])
    func appDropsInstallOnTheSelectedDevice(platform: DevicePlatform) async throws {
        let android = platform == .android
        let device = DeviceDescriptor(
            id: "QA", name: "App Install", kind: android ? .emulator : .simulator,
            platform: platform, osVersion: "1", modelName: "Phone", state: .booted, backendID: "fake"
        )
        let (mirror, session) = try await connectedMirror(device)
        let apps = mirror.apps(for: session)
        let first = URL(filePath: android ? "/tmp/Recipes.apk" : "/tmp/Recipes.app")
        let second = URL(filePath: android ? "/tmp/Timers.apk" : "/tmp/Timers.ipa")
        let wrongPlatform = URL(filePath: android ? "/tmp/Notes.ipa" : "/tmp/Notes.apk")
        #expect(mirror.acceptsAppDrop([first, second]))
        #expect(!mirror.acceptsAppDrop([first, wrongPlatform]))
        let remote = try #require(URL(string: "https://example.test/\(first.lastPathComponent)"))
        #expect(!mirror.acceptsAppDrop([remote]))
        mirror.installDroppedApps([first, second])

        for _ in 0..<200 where mirror.notice == nil {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(mirror.notice?.title == "2 Apps Installed")
        #expect(session.events == [.install(first), .install(second)])
        #expect(apps.apps.contains { $0.bundleID == "com.example.Recipes" })
        #expect(apps.apps.contains { $0.bundleID == "com.example.Timers" })
    }
}

// MARK: Watch frame

@MainActor
struct WatchFrameButtonTests {
    private static let ultra = DeviceDescriptor(
        id: "ULTRA", name: "Apple Watch Ultra 2 (49mm)", kind: .simulator, platform: .watchOS, osVersion: "26.2",
        modelName: "Apple Watch Ultra 2 (49mm)", state: .booted, backendID: "fake")
    private static let series = DeviceDescriptor(
        id: "SERIES", name: "Apple Watch Series 11 (46mm)", kind: .simulator, platform: .watchOS, osVersion: "26.2",
        modelName: "Apple Watch Series 11 (46mm)", state: .booted, backendID: "fake")
    private static let screen = CGSize(width: 205, height: 251)

    /// Where a click lands on `button` in a mirror of `bounds`.
    private func viewPoint(of button: DeviceShape.SideButton, in geometry: MirrorGeometry) -> CGPoint {
        let rect = geometry.buttonRect(button)
        return CGPoint(x: geometry.canvasRect.minX + rect.midX * geometry.scale,
                       y: geometry.canvasRect.minY + rect.midY * geometry.scale)
    }

    @Test func theUltraHasTheCrownTheSideAndTheActionButton() {
        let shape = DeviceShapeCatalog.shape(for: Self.ultra, screenSize: Self.screen)
        #expect(shape.buttons.map(\.control) == [.button(.home), .button(.side), .button(.action)])
        #expect(shape.buttons.allSatisfy { $0.holds })
        // The crown stands out further than the buttons.
        #expect(shape.buttons[0].depth > shape.buttons[1].depth)
        #expect(shape.margin > shape.buttons[0].depth)
        let other = DeviceShapeCatalog.shape(for: Self.series, screenSize: CGSize(width: 208, height: 248))
        #expect(other.buttons.map(\.control) == [.button(.home), .button(.side)])
    }

    @Test(arguments: [CGSize(width: 300, height: 360), CGSize(width: 900, height: 1000)])
    func eachButtonIsHitWhereItIsDrawn(bounds: CGSize) {
        let shape = DeviceShapeCatalog.shape(for: Self.ultra, screenSize: Self.screen)
        let geometry = MirrorGeometry(displaySize: Self.screen, shape: shape, bounds: CGRect(origin: .zero, size: bounds))
        for button in shape.buttons {
            #expect(geometry.control(at: viewPoint(of: button, in: geometry)) == button.control)
        }
        // The middle of the screen is the screen, not a button.
        let middle = geometry.viewPoint(forDisplayPoint: CGPoint(x: Self.screen.width / 2, y: Self.screen.height / 2))
        #expect(geometry.control(at: middle) == nil)
        // The side button is on the right, the Action button on the left.
        let side = viewPoint(of: shape.buttons[1], in: geometry)
        let action = viewPoint(of: shape.buttons[2], in: geometry)
        #expect(side.x > geometry.screenViewRect.maxX)
        #expect(action.x < geometry.screenViewRect.minX)
    }

    @Test func aClickPressesAndAHoldHolds() {
        let shape = DeviceShapeCatalog.shape(for: Self.ultra, screenSize: Self.screen)
        #expect(shape.click(on: .button(.side), heldFor: .milliseconds(120)) == .press(.button(.side)))
        #expect(shape.click(on: .button(.side), heldFor: .milliseconds(2500)) == .hold(.side, .milliseconds(2500)))
        #expect(shape.click(on: .button(.action), heldFor: FrameControl.holdThreshold) == .hold(.action, FrameControl.holdThreshold))
        #expect(shape.click(on: .button(.home), heldFor: .seconds(1)) == .hold(.home, .seconds(1)))
        // A phone's volume buttons are pressed however long the click.
        let phone = DeviceShape.make(.phoneWithIsland, screenSize: CGSize(width: 402, height: 874))
        #expect(phone.click(on: .button(.volumeUp), heldFor: .seconds(3)) == .press(.button(.volumeUp)))
    }

    @Test func holdingTheSideButtonOfAnIPhoneOrIPadHoldsTheLockButtonForSiri() {
        let screens: [(DeviceShape.Family, CGSize)] = [
            (.phoneWithIsland, CGSize(width: 402, height: 874)),
            (.phoneWithNotch, CGSize(width: 390, height: 844)),
            (.phoneWithHomeButton, CGSize(width: 375, height: 667)),
            (.tablet, CGSize(width: 834, height: 1210)),
            (.tabletWithHomeButton, CGSize(width: 768, height: 1024)),
        ]
        for (family, size) in screens {
            let shape = DeviceShape.make(family, screenSize: size)
            // A short click still locks.
            #expect(shape.click(on: .button(.lock), heldFor: .milliseconds(120)) == .press(.button(.lock)), "\(family)")
            #expect(
                shape.click(on: .button(.lock), heldFor: FrameControl.holdThreshold - .milliseconds(1))
                    == .press(.button(.lock)), "\(family)")
            // A hold of the threshold or longer holds it for as long as the mouse button was down.
            #expect(
                shape.click(on: .button(.lock), heldFor: FrameControl.holdThreshold)
                    == .hold(.lock, FrameControl.holdThreshold), "\(family)")
            #expect(shape.click(on: .button(.lock), heldFor: .seconds(2)) == .hold(.lock, .seconds(2)), "\(family)")
            // The volume buttons and the mute switch only ever press.
            #expect(shape.click(on: .button(.volumeDown), heldFor: .seconds(2)) == .press(.button(.volumeDown)), "\(family)")
        }
        // A drawn Home button, where there is one, is still pressed.
        let homeButton = DeviceShape.make(.phoneWithHomeButton, screenSize: CGSize(width: 375, height: 667))
        #expect(homeButton.click(on: .button(.home), heldFor: .seconds(2)) == .press(.button(.home)))
    }

    @Test func holdingTheSideButtonReachesASimulatorAsAHoldOfLockAndARealDeviceAsSiri() async throws {
        let phone = DeviceDescriptor(
            id: "PHONE-SIM", name: "iPhone 17", kind: .simulator, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17",
            state: .booted, backendID: "fake")
        let (mirror, session) = try await connectedMirror(phone)
        let shape = DeviceShape.make(.phoneWithIsland, screenSize: CGSize(width: 402, height: 874))
        mirror.click(shape.click(on: .button(.lock), heldFor: .milliseconds(80)))
        mirror.click(shape.click(on: .button(.lock), heldFor: .milliseconds(1400)))
        let sent = try await events(of: session, count: 2, where: isButton)
        #expect(sent == [.button(.lock), .heldButton(.lock, .milliseconds(1400))])

        // A real device cannot hold a button for the person; it starts Siri instead.
        let real = DeviceDescriptor(
            id: "PHONE-REAL", name: "Person's iPhone", kind: .physical, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17",
            state: .booted, backendID: "fake", connection: .usb)
        let (realMirror, realSession) = try await connectedMirror(real)
        realMirror.click(shape.click(on: .button(.lock), heldFor: .milliseconds(80)))
        realMirror.click(shape.click(on: .button(.lock), heldFor: .milliseconds(1400)))
        let realSent = try await events(of: realSession, count: 2, where: isButton)
        #expect(realSent == [.button(.lock), .button(.siri)])
    }

    @Test func theSideButtonsHelpSaysWhatAHoldDoesAndWhereItCannot() {
        func device(_ platform: DevicePlatform, kind: DeviceKind = .simulator, slim: Bool = false) -> DeviceDescriptor {
            DeviceDescriptor(
                id: "D", name: "D", kind: kind, platform: platform, osVersion: "26.3", modelName: "iPhone 17",
                state: .booted, backendID: "fake", isSlim: slim)
        }
        let side = FrameControl.button(.lock)
        #expect(side.help(on: device(.iOS)) == "Side Button. Click to lock; hold to start Siri, which listens while you hold.")
        #expect(side.help(on: device(.iPadOS)).contains("hold to start Siri"))
        #expect(side.help(on: device(.iOS, kind: .physical)).contains("hold to start Siri"))
        // A slim boot leaves the services Siri needs off, and the tag says so.
        let slim = side.help(on: device(.iOS, slim: true))
        #expect(slim.contains("booted slim") && slim.contains("Siri off"), "\(slim)")
        // Other buttons keep their names.
        #expect(FrameControl.button(.volumeUp).help(on: device(.iOS, slim: true)) == "Volume Up")
        #expect(FrameControl.button(.side).help(on: device(.watchOS)) == "Side Button")
    }

    @Test func clicksAndHoldsReachTheSessionAsTheRightButtonAndTime() async throws {
        let (mirror, session) = try await connectedMirror(Self.ultra)
        let shape = DeviceShapeCatalog.shape(for: Self.ultra, screenSize: Self.screen)
        mirror.click(shape.click(on: .button(.side), heldFor: .milliseconds(90)))
        mirror.click(shape.click(on: .button(.action), heldFor: .milliseconds(1200)))
        mirror.click(shape.click(on: .button(.home), heldFor: .milliseconds(40)))
        let sent = try await events(of: session, count: 3, where: isButton)
        #expect(sent == [.button(.side), .heldButton(.action, .milliseconds(1200)), .button(.home)])
    }
}

// MARK: Slim choice

@MainActor
struct SlimChoiceTests {
    private static func simulator(_ id: String, state: DeviceState = .shutdown, slim: Bool = false) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: id, kind: .simulator, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17",
            state: state, backendID: "fake", isSlim: slim)
    }

    private func settle(_ list: DeviceListModel, _ id: DeviceID) async throws {
        for _ in 0..<300 where list.isTransitioning(id) {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(!list.isTransitioning(id))
        #expect(list.errorMessage == nil)
    }

    private func isSlim(_ backend: FakeBackend, _ id: DeviceID) async throws -> Bool {
        try #require(try await backend.devices().first { $0.id == id }).isSlim
    }

    @Test func theChoiceIsRememberedPerSimulatorAndUsedAtTheNextStart() async throws {
        let suite = "SlimChoice-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(false, forKey: Preferences.startSimulatorsSlim)

        let backend = FakeBackend(devices: [Self.simulator("A", state: .booted), Self.simulator("B")])
        let registry = DeviceRegistry(backends: [backend])
        let list = DeviceListModel(registry: registry, store: defaults)
        await list.reload()

        // Restart as Slim Simulator: slim now, and at the next Start.
        list.restart("A", choosingSlim: true)
        try await settle(list, "A")
        #expect(try await isSlim(backend, "A"))
        try await backend.shutdown("A")
        list.boot("A")
        try await settle(list, "A")
        #expect(try await isSlim(backend, "A"))

        // A simulator nobody chose for follows the setting.
        #expect(!list.startsSlim("B"))
        list.boot("B")
        try await settle(list, "B")
        #expect(try await isSlim(backend, "B") == false)
        defaults.set(true, forKey: Preferences.startSimulatorsSlim)
        #expect(list.startsSlim("B"))
        #expect(list.startsSlim("A"))

        // Restart as Full Simulator wins over the setting, and survives a relaunch.
        list.restart("A", choosingSlim: false)
        try await settle(list, "A")
        #expect(try await isSlim(backend, "A") == false)
        let relaunched = DeviceListModel(registry: registry, store: defaults)
        #expect(!relaunched.startsSlim("A"))
        #expect(relaunched.startsSlim("B"))
        #expect(relaunched.slimChoices == ["A": false])
        // The choice is kept where the simulator backend reads it at every start, and a choice
        // made in the browser page (which the backend keeps) shows here.
        #expect(SimulatorSlimChoices(store: defaults).choice(for: "A") == false)
        SimulatorSlimChoices(store: defaults).set(true, for: "B")
        #expect(relaunched.slimChoices == ["A": false, "B": true])
    }

    @Test func fleetBootsExplainTemporaryServicesAndSiriExceptions() {
        var device = Self.simulator("A", state: .booted, slim: true)
        let side = FrameControl.button(.lock)
        device.serviceTier = .init(.lean)
        #expect(SlimDetails.title(device) == "Lean Simulator")
        #expect(SlimDetails.explanation(device).contains("some background services"))
        #expect(SlimDetails.restartTitle(device) == "Restart with Saved Settings")
        #expect(side.help(on: device).contains("Siri off"))
        device.serviceTier = .init(.slim, keep: [.siri, .contacts])
        #expect(SlimDetails.title(device) == "Slim Simulator")
        #expect(SlimDetails.explanation(device).contains("Features kept on: contacts, siri."))
        #expect(SlimDetails.restartTitle(device) == "Restart with Saved Settings")
        #expect(side.help(on: device).contains("hold to start Siri if available"))
        device.isSlim = false
        device.serviceTier = .init(.stock)
        #expect(SlimDetails.title(device) == "Full Simulator")
        #expect(SlimDetails.explanation(device).contains("normal services"))
    }

    @Test func theDetailsOfferTheOtherWay() {
        let slim = Self.simulator("A", state: .booted, slim: true)
        let full = Self.simulator("B", state: .booted)
        #expect(SlimDetails.title(slim) == "Slim Simulator")
        #expect(SlimDetails.restartTitle(slim) == "Restart as Full Simulator")
        #expect(SlimDetails.title(full) == "Full Simulator")
        #expect(SlimDetails.restartTitle(full) == "Restart as Slim Simulator")
        #expect(full.canStartSlim)
        // iPhones and iPads on iOS or iPadOS 18.5 or later are offered it, others are not.
        var iPad = full
        iPad.platform = .iPadOS
        iPad.osVersion = "27.0"
        #expect(iPad.canStartSlim)
        var watch = full
        watch.platform = .watchOS
        #expect(!watch.canStartSlim)
        var older = full
        older.osVersion = "18.4"
        #expect(!older.canStartSlim)
        var emulator = full
        emulator.kind = .emulator
        emulator.platform = .android
        #expect(!emulator.canStartSlim)
    }
}

// MARK: Shared cache

@MainActor
struct SharedCacheDetailsTests {
    private static let runtime = "com.apple.CoreSimulator.SimRuntime.iOS-26-3"

    private static func simulator(_ id: String, state: DeviceState = .booted, cache: SharedCacheStatus?) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: id, kind: .simulator, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17",
            state: state, backendID: "fake", sharedCache: cache, runtimeID: runtime)
    }

    @Test func theRowShowsOnlyWhenTheCacheIsMissingOrNeedsARestart() {
        #expect(SharedCacheDetails.value(Self.simulator("A", cache: .missing)) == "Missing")
        #expect(SharedCacheDetails.value(Self.simulator("A", cache: .restartNeeded)) == "Restart Needed")
        #expect(SharedCacheDetails.value(Self.simulator("A", cache: .present)) == nil)
        #expect(SharedCacheDetails.value(Self.simulator("A", cache: nil)) == nil)
    }

    @Test func theDetailsExplainTheCostAndTheCommands() {
        let missing = Self.simulator("A", cache: .missing)
        #expect(SharedCacheDetails.title == "Shared Cache")
        #expect(SharedCacheDetails.explanation(missing).contains("several times the memory"))
        #expect(SharedCacheDetails.explanation(missing).contains("about 4 GB"))
        #expect(SharedCacheDetails.explanation(missing).contains("macOS update"))
        #expect(SharedCacheDetails.commands(missing).contains("xcrun simctl runtime dyld_shared_cache update \(Self.runtime)"))
        #expect(SharedCacheDetails.commands(missing).contains("remove"))
        let built = Self.simulator("A", cache: .restartNeeded)
        #expect(SharedCacheDetails.explanation(built).contains("once it restarts"))
        // The question before a build names the runtime and what it costs.
        #expect(SharedCacheDetails.confirmation(missing) == "Build the shared cache of iOS \(missing.osVersion)?")
        #expect(SharedCacheDetails.confirmationMessage.contains("a few minutes"))
        #expect(SharedCacheDetails.confirmationMessage.contains("about 4 GB"))
    }

    @Test func buildingMarksRunningSimulatorsForARestartAndAFailureIsShown() async throws {
        let backend = FakeBackend(devices: [Self.simulator("A", cache: .missing), Self.simulator("B", state: .shutdown, cache: .missing)])
        backend.setRuntimes([
            SimulatorRuntimeCache(
                runtimeID: Self.runtime, name: "iOS 26.3", platform: .iOS, version: "26.3.1", build: "23A000", status: .missing)
        ])
        let registry = DeviceRegistry(backends: [backend])
        let list = DeviceListModel(registry: registry, store: nil)
        await list.reload()

        backend.failBuilds(with: .operationFailed("The disk is full."))
        list.buildSharedCache(for: try #require(list.device("A")))
        #expect(list.sharedCacheBuilds[Self.runtime] == .building)
        try await settle(list)
        #expect(list.sharedCacheBuilds[Self.runtime] == .failed(DeviceError.operationFailed("The disk is full.").localizedDescription))

        backend.failBuilds(with: nil)
        list.buildSharedCache(for: try #require(list.device("A")))
        try await settle(list)
        #expect(list.sharedCacheBuilds[Self.runtime] == nil)
        #expect(backend.builtRuntimes == [Self.runtime])
        #expect(list.device("A")?.sharedCache == .restartNeeded)
        #expect(list.device("B")?.sharedCache == .present)
    }

    private func settle(_ list: DeviceListModel) async throws {
        for _ in 0..<300 where list.sharedCacheBuilds[Self.runtime] == .building {
            try await Task.sleep(for: .milliseconds(10))
        }
        // The list is read again after the build ends.
        try await Task.sleep(for: .milliseconds(50))
    }
}

// MARK: Info tab

struct DeviceInfoTextTests {
    /// The screen row with ordinary spaces.
    private func screen(_ info: DisplayInfo?) -> String? {
        DeviceInfoText.screen(info)?.replacingOccurrences(of: "\u{00A0}", with: " ")
    }

    @Test func theScreenInPointsPixelsAndScale() {
        #expect(DeviceInfoText.screen(DisplayInfo(pixelSize: CGSize(width: 1206, height: 2622), scale: 3))?.contains(" × ") == false)
        #expect(screen(DisplayInfo(pixelSize: CGSize(width: 1206, height: 2622), scale: 3))
            == "402 × 874 pt, 1206 × 2622 px, @3x")
        #expect(screen(DisplayInfo(pixelSize: CGSize(width: 410, height: 502), scale: 2))
            == "205 × 251 pt, 410 × 502 px, @2x")
        #expect(DeviceInfoText.screen(nil) == nil)
        #expect(DeviceInfoText.screen(DisplayInfo(pixelSize: .zero, scale: 3)) == nil)
    }

    @Test func pairsAreReadFromSimctl() {
        let json = """
        {
          "pairs" : {
            "5A1F0E0C-0000-4000-8000-000000000001" : {
              "watch" : { "name" : "Apple Watch Ultra 2 (49mm)", "udid" : "WATCH-1", "state" : "Booted" },
              "phone" : { "name" : "iPhone 17 Pro", "udid" : "PHONE-1", "state" : "Shutdown" },
              "state" : "(active, disconnected)"
            }
          }
        }
        """
        #expect(SimulatorPairs.parse(Data(json.utf8)) == [SimulatorPair(watch: "WATCH-1", phone: "PHONE-1", phoneName: "iPhone 17 Pro")])
        #expect(SimulatorPairs.parse(Data("{\"pairs\":{}}".utf8)).isEmpty)
        let pairs = SimulatorPairs.parse(Data(json.utf8))
        let watch = DeviceDescriptor(id: "WATCH-1", name: "Watch", kind: .simulator, platform: .watchOS, osVersion: "26.2",
                                     modelName: "Apple Watch Ultra 2 (49mm)", state: .booted, backendID: "fake")
        #expect(DeviceInfoText.pairedPhone(of: watch, in: pairs)?.phoneName == "iPhone 17 Pro")
        let other = DeviceDescriptor(id: "WATCH-2", name: "Watch", kind: .simulator, platform: .watchOS, osVersion: "26.2",
                                     modelName: "Apple Watch", state: .booted, backendID: "fake")
        #expect(DeviceInfoText.pairedPhone(of: other, in: pairs) == nil)
        var phone = watch
        phone.platform = .iOS
        #expect(DeviceInfoText.pairedPhone(of: phone, in: pairs) == nil)
        #expect(SimulatorPairs.parse(Data("not json".utf8)).isEmpty)
    }
}

// MARK: Bottom bar and agent banner

@MainActor
struct AgentDrivingBannerTests {
    @Test func theBannerNamesTheAgent() {
        let agent = AgentActivity(client: AgentClient(name: "Claude Code", version: "2.1"), tool: "tap",
                                  summary: "Tap “Sign In”", deviceID: "PHONE", startedAt: .now, finishedAt: nil,
                                  outcome: .running)
        #expect(AgentDrivingBanner.title(agent) == "Claude Code is using this device")
    }

    @Test func theInfoTabSaysTheMirrorsState() {
        #expect(SessionCard.status(of: .live) == "Live")
        #expect(SessionCard.status(of: .connecting) == "Connecting")
        #expect(SessionCard.status(of: .failed("The simulator quit.")) == "Can’t Connect")
        #expect(SessionCard.status(of: .stopped) == "Stopped")
    }
}

// MARK: Pictures for review

/// Renders the watch frames and the Info tab, for review. The images are written only when
/// `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set `TEST_RUNNER_TETHER_SNAPSHOT_DIR`);
/// otherwise the test only checks that they render.
@MainActor
struct MirrorPolishSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    /// Light alone checks that a view renders; an export of review pictures has dark as well.
    private static var schemes: [ColorScheme] { folder == nil ? [.light] : [.light, .dark] }

    @Test func watchFramesRender() throws {
        let watches = [
            ("watch-ultra", DeviceDescriptor(
                id: "ULTRA", name: "Apple Watch Ultra 2 (49mm)", kind: .simulator, platform: .watchOS, osVersion: "26.2",
                modelName: "Apple Watch Ultra 2 (49mm)", state: .shutdown, backendID: "fake"), CGSize(width: 205, height: 251)),
            ("watch-series", DeviceDescriptor(
                id: "SERIES", name: "Apple Watch Series 11 (46mm)", kind: .simulator, platform: .watchOS, osVersion: "26.2",
                modelName: "Apple Watch Series 11 (46mm)", state: .shutdown, backendID: "fake"), CGSize(width: 208, height: 248)),
        ]
        for (name, device, screen) in watches {
            for dark in Self.schemes.map({ $0 == .dark }) {
                let view = MirrorNSView(frame: CGRect(x: 0, y: 0, width: 360, height: 400))
                view.configure(MirrorNSView.Configuration(device: device, showsTouches: false, placeholderDisplaySize: screen))
                try render(view, dark: dark, name: "\(name)-\(dark ? "dark" : "light")")
            }
        }
    }

    @Test func infoTabRenders() async throws {
        let devices = [
            DeviceDescriptor(id: "SLIM", name: "iPhone 17 Pro", kind: .simulator, platform: .iOS, osVersion: "26.3",
                             modelName: "iPhone 17 Pro", modelIdentifier: "iPhone18,1", state: .booted, backendID: "fake",
                             isSlim: true),
            DeviceDescriptor(id: "FULL", name: "iPhone 17", kind: .simulator, platform: .iOS, osVersion: "26.3",
                             modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "fake"),
            DeviceDescriptor(id: "EMU", name: "Pixel 9", kind: .emulator, platform: .android, osVersion: "15",
                             modelName: "Pixel 9", state: .booted, backendID: "fake"),
            DeviceDescriptor(id: "WATCH", name: "Apple Watch Ultra 2 (49mm)", kind: .simulator, platform: .watchOS,
                             osVersion: "26.2", modelName: "Apple Watch Ultra 2 (49mm)", modelIdentifier: "Watch7,5",
                             state: .booted, backendID: "fake"),
            DeviceDescriptor(id: "CACHE", name: "iPhone 16e", kind: .simulator, platform: .iOS, osVersion: "26.3",
                             modelName: "iPhone 16e", modelIdentifier: "iPhone17,5", state: .booted, backendID: "fake",
                             sharedCache: .missing, runtimeID: "com.apple.CoreSimulator.SimRuntime.iOS-26-3"),
        ]
        let registry = DeviceRegistry(backends: [FakeBackend(devices: devices)])
        let model = AppModel(environment: AppEnvironment(
            registry: registry, agentServer: FakeAgentServer(), approvals: ApprovalCenter(),
            simulatorPairs: { [SimulatorPair(watch: "WATCH", phone: "FULL", phoneName: "iPhone 17")] }
        ))
        await model.devices.reload()
        for device in devices {
            let mirror = model.mirror(for: device)
            mirror.connect()
            for _ in 0..<200 where mirror.phase != .live {
                try await Task.sleep(for: .milliseconds(10))
            }
        }
        for (name, device) in zip(["slim", "full", "android", "watch", "missing-cache"], devices) {
            for scheme in Self.schemes {
                // The pane reads the pair in a task, which an off-screen window may not run in time.
                let pair = DeviceInfoText.pairedPhone(of: device, in: [SimulatorPair(watch: "WATCH", phone: "FULL", phoneName: "iPhone 17")])
                let pane = DeviceInfoPane(device: device, pairedPhone: pair).environment(model)
                try renderInWindow(pane, scheme: scheme, size: CGSize(width: WindowLayout.inspectorWidth, height: 560),
                                   name: "info-\(name)-\(scheme == .dark ? "dark" : "light")")
            }
        }
        // The (i) popover's content, as it opens beside the row.
        for scheme in Self.schemes {
            let details = SharedCacheDetails(device: devices[4]).environment(model)
            try renderInWindow(details, scheme: scheme, size: CGSize(width: 280, height: 440),
                               name: "info-shared-cache-details-\(scheme == .dark ? "dark" : "light")")
        }
    }

    @Test func mcpPillAndPopoverRender() async throws {
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend(devices: [])]), agentServer: FakeAgentServer(),
            approvals: ApprovalCenter()
        ))
        let agent = AgentClient(name: "Claude Code", version: "2.1")
        let now = Date()
        let calls: [(String, String, AgentActivity.Outcome)] = [
            ("tap", "Tap “Sign In” at (196, 540)", .running),
            ("type_text", "Type “hello@example.com”", .succeeded),
            ("screenshot", "Screenshot of the whole screen", .succeeded),
            ("launch_app", "Launch com.example.Notes", .failed("The app is not installed on this device.")),
        ]
        for (index, call) in calls.enumerated().reversed() {
            let started = now.addingTimeInterval(-Double(index) * 7)
            model.activity.apply(AgentActivity(
                client: agent, tool: call.0, summary: call.1, deviceID: "PHONE", startedAt: started,
                finishedAt: call.2 == .running ? nil : started.addingTimeInterval(0.4), outcome: call.2
            ))
        }
        let window = WindowState(isDeviceWindow: true, showsInspector: false)
        for scheme in Self.schemes {
            let suffix = scheme == .dark ? "dark" : "light"
            try renderInWindow(
                MCPPopover(deviceID: "PHONE") {}.environment(model), scheme: scheme,
                size: CGSize(width: 320, height: 420), name: "mcp-popover-\(suffix)"
            )
            try renderInWindow(
                MCPPopover(deviceID: "OTHER") {}.environment(model), scheme: scheme,
                size: CGSize(width: 320, height: 260), name: "mcp-popover-empty-\(suffix)"
            )
            try renderInWindow(
                MCPPill(window: window, deviceID: "PHONE").environment(model).padding(8), scheme: scheme,
                size: CGSize(width: 110, height: 54), name: "mcp-pill-\(suffix)"
            )
        }
    }

    @Test func bottomBarAndAgentBannerRender() async throws {
        let phone = DeviceDescriptor(id: "PHONE", name: "iPhone 17 Pro", kind: .simulator, platform: .iOS, osVersion: "26.3",
                                     modelName: "iPhone 17 Pro", modelIdentifier: "iPhone18,1", state: .booted, backendID: "fake")
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend(devices: [phone])]), agentServer: FakeAgentServer(),
            approvals: ApprovalCenter()
        ))
        await model.devices.reload()
        let mirror = model.mirror(for: phone)
        mirror.connect()
        for _ in 0..<200 where mirror.phase != .live {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(mirror.phase == .live)
        let barWindow = WindowState(isDeviceWindow: true, showsInspector: false)
        for scheme in Self.schemes {
            try renderInWindow(MirrorBottomBar(mirror: mirror, window: barWindow).environment(model).padding(10),
                               scheme: scheme, size: CGSize(width: 320, height: 60),
                               name: "bottom-bar-\(scheme == .dark ? "dark" : "light")")
        }
        model.activity.apply(AgentActivity(
            client: AgentClient(name: "Claude Code", version: "2.1"), tool: "tap", summary: "Tap “Sign In” at (196, 540)",
            deviceID: "PHONE", startedAt: .now, finishedAt: nil, outcome: .running
        ))
        for scheme in Self.schemes {
            try renderInWindow(AgentDrivingBanner(deviceID: "PHONE", window: barWindow).environment(model).padding(10),
                               scheme: scheme, size: CGSize(width: 420, height: 56),
                               name: "agent-banner-\(scheme == .dark ? "dark" : "light")")
        }
    }

    /// The Start button on a shut-down device, in the system accent and, in an export of review
    /// pictures, in palette themes' too. Drawn as in the key window: the off-screen window is never
    /// key, and an inactive window draws prominent buttons grey.
    @Test func startButtonRenders() async throws {
        let device = DeviceDescriptor(id: "OFF", name: "iPhone 17", kind: .simulator, platform: .iOS, osVersion: "26.3",
                                      modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .shutdown, backendID: "fake")
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [FakeBackend(devices: [device])]), agentServer: FakeAgentServer(),
            approvals: ApprovalCenter()
        ))
        await model.devices.reload()
        let window = WindowState(isDeviceWindow: true, showsInspector: false)
        let themeIDs: [String?] = Self.folder == nil ? [nil] : [nil, "rose-pine", "dracula"]
        for themeID in themeIDs {
            let content = DeviceContentView(device: device, window: window)
                .environment(model)
                .environment(\.controlActiveState, .key)
            try renderInWindow(content, scheme: .dark,
                               size: CGSize(width: 420, height: 640), themeID: themeID,
                               name: "start-button-\(themeID ?? "system")")
        }
    }

    /// Renders the mirror's layers in a window that is never ordered in.
    private func render(_ view: MirrorNSView, dark: Bool, name: String) throws {
        let appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.backgroundColor = dark ? NSColor(white: 0.12, alpha: 1) : NSColor(white: 0.96, alpha: 1)
        window.contentView = view
        defer { window.contentView = nil }
        view.layoutSubtreeIfNeeded()
        view.layout()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.2))
        try write(view.layer, size: view.bounds.size, flipped: false, appearance: appearance,
                  background: window.backgroundColor, name: name)
    }

    /// A SwiftUI view is drawn partly by AppKit, which `ImageRenderer` leaves out: render a
    /// hosting view's layer instead, in a window that is never ordered in.
    private func renderInWindow(_ view: some View, scheme: ColorScheme, size: CGSize, themeID: String? = nil, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        if let themeID { themes.selectedThemeID = themeID }
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
            .background(.background))
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.wantsLayer = true
        let appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        hosting.appearance = appearance
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.contentView = hosting
        defer { window.contentView = nil }
        hosting.layoutSubtreeIfNeeded()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.4))
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        try write(hosting.layer, size: size, flipped: hosting.isFlipped, appearance: appearance, background: nil, name: name)
    }

    private func write(_ layer: CALayer?, size: CGSize, flipped: Bool, appearance: NSAppearance?, background: NSColor?, name: String) throws {
        let layer = try #require(layer)
        let bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * 2), pixelsHigh: Int(size.height * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        let context = try #require(NSGraphicsContext(bitmapImageRep: bitmap)).cgContext
        if let background {
            context.setFillColor(background.cgColor)
            context.fill(CGRect(x: 0, y: 0, width: size.width * 2, height: size.height * 2))
        }
        context.scaleBy(x: 2, y: 2)
        if flipped || layer.isGeometryFlipped {
            context.translateBy(x: 0, y: size.height)
            context.scaleBy(x: 1, y: -1)
        }
        appearance?.performAsCurrentDrawingAppearance { layer.render(in: context) }
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}
