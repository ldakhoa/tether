import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

@MainActor
struct UpdatesTests {
    private static let feed = URL(string: "https://example.com/releases/latest/download/appcast.xml")!
    private static let keyed = UpdateConfiguration(feedURL: feed, publicKey: "c2FtcGxlLXB1YmxpYy1rZXk=")
    private static let keyless = UpdateConfiguration(feedURL: feed, publicKey: "")
    private static let plainLaunch = LaunchOptions(arguments: [], environment: [:])

    // MARK: When the updater runs

    @Test func runsOnlyInAReleaseLaunchWithAKey() {
        #expect(UpdateAvailability.decide(configuration: Self.keyed, options: Self.plainLaunch, startsHidden: false, isDebugBuild: false) == .available)
        #expect(UpdateAvailability.decide(configuration: Self.keyless, options: Self.plainLaunch, startsHidden: false, isDebugBuild: false) == .notConfigured)
        let noFeed = UpdateConfiguration(feedURL: nil, publicKey: "key")
        #expect(UpdateAvailability.decide(configuration: noFeed, options: Self.plainLaunch, startsHidden: false, isDebugBuild: false) == .notConfigured)
    }

    @Test func neverRunsInDevelopmentLaunches() {
        func decide(_ options: LaunchOptions, hidden: Bool = false, debug: Bool = false) -> UpdateAvailability {
            UpdateAvailability.decide(configuration: Self.keyed, options: options, startsHidden: hidden, isDebugBuild: debug)
        }
        #expect(decide(Self.plainLaunch, debug: true) == .development)
        #expect(decide(LaunchOptions(arguments: [], environment: ["XCTestConfigurationFilePath": "/x"])) == .development)
        #expect(decide(LaunchOptions(arguments: ["--demo"], environment: [:])) == .development)
        #expect(decide(LaunchOptions(arguments: [], environment: ["TETHER_DEMO": "1"])) == .development)
        let agent = LaunchOptions(arguments: [Tether.launchedByAgentArgument], environment: [:])
        #expect(decide(agent, hidden: true) == .development)
        // An agent's launch that shows the window (the server is off) is the person's.
        #expect(decide(agent, hidden: false) == .available)
        // A debug build says why it never checks, even without a key.
        #expect(UpdateAvailability.decide(configuration: Self.keyless, options: Self.plainLaunch, startsHidden: false, isDebugBuild: true) == .development)
    }

    @Test func thisTestHostNeverStartsTheUpdater() {
        let model = UpdatesModel.make(options: .current, startsHidden: true, configuration: Self.keyed)
        #expect(model.availability == .development)
        model.start()
        #expect(!model.isRunning)
        #expect(!model.canCheck)
    }

    @Test func startsTheDriverOnlyWhenAvailable() {
        for availability in [UpdateAvailability.notConfigured, .development] {
            let driver = FakeUpdateDriver()
            let model = UpdatesModel(availability: availability, driver: driver)
            model.start()
            model.checkForUpdates()
            #expect(driver.startCount == 0)
            #expect(driver.checkCount == 0)
            #expect(model.unavailableReason == availability.explanation)
        }
        let driver = FakeUpdateDriver()
        let model = UpdatesModel(availability: .available, driver: driver)
        model.start()
        model.start()
        #expect(driver.startCount == 1)
        #expect(model.isRunning)
        #expect(model.unavailableReason == nil)
    }

    @Test func aFailedStartDisablesChecksAndSaysSo() {
        struct Broken: Error {}
        let driver = FakeUpdateDriver()
        driver.startFailure = Broken()
        let model = UpdatesModel(availability: .available, driver: driver)
        model.start()
        #expect(!model.isRunning)
        #expect(!model.canCheck)
        #expect(model.unavailableReason != nil)
    }

    @Test func notConfiguredSaysUpdatesAreNotSetUp() {
        #expect(UpdateAvailability.notConfigured.explanation?.contains("not set up in this build") == true)
        #expect(UpdateAvailability.available.explanation == nil)
    }

    // MARK: Settings and the menu item

    @Test func settingsMapToTheUpdater() {
        let checked = Date(timeIntervalSince1970: 1_800_000_000)
        let driver = FakeUpdateDriver(lastUpdateCheckDate: checked)
        let model = UpdatesModel(availability: .available, driver: driver)
        model.start()
        #expect(model.checksAutomatically)
        #expect(!model.downloadsAutomatically)
        #expect(model.lastCheck == checked)
        #expect(model.lastCheckText.hasPrefix("Last checked "))

        model.setDownloadsAutomatically(true)
        #expect(driver.automaticallyDownloadsUpdates)
        #expect(model.downloadsAutomatically)
        model.setChecksAutomatically(false)
        #expect(!driver.automaticallyChecksForUpdates)
        #expect(!model.checksAutomatically)

        // A change the updater makes itself (Sparkle's own window) shows too.
        driver.automaticallyChecksForUpdates = true
        #expect(model.checksAutomatically)
        driver.lastUpdateCheckDate = nil
        model.refresh()
        #expect(model.lastCheckText == "Never checked")
    }

    @Test func settingsDoNothingWhileTheUpdaterIsOff() {
        let driver = FakeUpdateDriver()
        let model = UpdatesModel(availability: .notConfigured, driver: driver)
        model.start()
        model.setChecksAutomatically(false)
        model.setDownloadsAutomatically(true)
        #expect(driver.automaticallyChecksForUpdates)
        #expect(!driver.automaticallyDownloadsUpdates)
        #expect(!model.canChangeSettings)
    }

    @Test func checkForUpdatesIsEnabledOnlyWhenTheUpdaterCanCheck() {
        let driver = FakeUpdateDriver()
        let model = UpdatesModel(availability: .available, driver: driver)
        #expect(!model.canCheck) // not started yet
        model.start()
        #expect(model.canCheck)
        model.checkForUpdates()
        #expect(driver.checkCount == 1)

        // A check under way disables the item until it ends.
        driver.canCheckForUpdates = false
        model.refresh()
        #expect(!model.canCheck)
        model.checkForUpdates()
        #expect(driver.checkCount == 1)
        driver.canCheckForUpdates = true
        model.refresh()
        #expect(model.canCheck)
    }

    @Test func menuItemSitsAfterAboutAndNamesItself() {
        #expect(SettingsItem.checkForUpdates.title + "…" == "Check for Updates…")
        var navigation = SettingsNavigation(selection: .advanced)
        navigation.search("updates automatically")
        #expect(navigation.visiblePanes == [.general])
        #expect(navigation.selection == .general)
        navigation.search("install idle")
        #expect(navigation.visiblePanes == [.general])
    }

    // MARK: The feed

    @Test func feedURLComesFromInfoPlist() throws {
        let info = try #require(Bundle.main.infoDictionary)
        let feed = try #require(info[UpdateConfiguration.feedURLKey] as? String)
        #expect(UpdateConfiguration.main.feedURL?.absoluteString == feed)
        let url = try #require(UpdateConfiguration.main.feedURL)
        #expect(url.scheme == "https")
        #expect(url.host() == "github.com")
        #expect(url.path().hasSuffix("/releases/latest/download/appcast.xml"))
        // The project carries the public half of the update key: 32 bytes, in Base64.
        let key = try #require(info[UpdateConfiguration.publicKeyKey] as? String)
        #expect(Data(base64Encoded: key)?.count == 32)
        #expect(UpdateConfiguration.main.isComplete)
    }

    @Test func configurationReadsAnInfoDictionary() {
        let complete = UpdateConfiguration(infoDictionary: [
            "SUFeedURL": "https://example.com/appcast.xml", "SUPublicEDKey": " key ",
        ])
        #expect(complete.feedURL == URL(string: "https://example.com/appcast.xml"))
        #expect(complete.publicKey == "key")
        #expect(complete.isComplete)
        let empty = UpdateConfiguration(infoDictionary: ["SUFeedURL": "", "SUPublicEDKey": ""])
        #expect(empty.feedURL == nil)
        #expect(!empty.isComplete)
        #expect(!UpdateConfiguration(infoDictionary: [:]).isComplete)
    }
}

/// Renders the Updates section, with and without a key, and Settings ▸ General around it.
/// The images are written only when `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`,
/// set `TEST_RUNNER_TETHER_SNAPSHOT_DIR`).
@MainActor
struct UpdatesSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    @Test func updatesSectionRenders() throws {
        let checked = Calendar.current.date(byAdding: .hour, value: -3, to: Date()) ?? Date()
        let withKey = UpdatesModel(availability: .available, driver: FakeUpdateDriver(lastUpdateCheckDate: checked))
        withKey.start()
        let withoutKey = UpdatesModel(availability: .notConfigured, driver: FakeUpdateDriver())
        withoutKey.start()
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: []), agentServer: FakeAgentServer(), approvals: ApprovalCenter()
        ))
        for (name, updates) in [("key", withKey), ("no-key", withoutKey)] {
            let section = Form { UpdatesSection(updates: updates, refreshesOnAppear: false) }.formStyle(.grouped)
            try render(section, size: CGSize(width: 520, height: name == "key" ? 250 : 280), name: "updates-\(name)")
        }
        for identity in [TetherIdentity.release, .nightly] {
            let section = Form {
                UpdatesSection(updates: withKey, refreshesOnAppear: false, identity: identity)
            }.formStyle(.grouped)
            try render(section, size: CGSize(width: 520, height: 300), name: "updates-\(identity.variant ?? "stable")")
        }
        let pane = GeneralSettingsPane().environment(model).environment(withKey)
        try render(pane, size: CGSize(width: 520, height: 820), name: "general-updates")
    }

    /// As `AppShellSnapshotTests`: a hosting view's layer, in a window that is never ordered in.
    private func render(_ view: some View, size: CGSize, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, .light)
            .frame(width: size.width, height: size.height))
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.wantsLayer = true
        let appearance = NSAppearance(named: .aqua)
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
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}
