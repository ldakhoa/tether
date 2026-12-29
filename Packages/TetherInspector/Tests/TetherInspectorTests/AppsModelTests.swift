import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct AppsModelTests {
    let base = makeFakeSession()

    init() {
        base.setApps([
            AppInfo(bundleID: "com.example.zeta", name: "zeta", version: "1.0", isDeveloperApp: true),
            AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", version: "26.3", isSystemApp: true),
            AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", version: "1.2", processID: 4242, isDeveloperApp: true),
            AppInfo(bundleID: "com.apple.Preferences", name: "Settings", version: "26.3", isSystemApp: true),
            AppInfo(bundleID: "com.apple.Keynote", name: "Keynote", version: "15.0"),
        ])
    }

    @Test func loadsAppsSortedByName() async {
        let model = AppsModel(session: base)
        await model.refresh()
        #expect(model.apps.map(\.name) == ["Keynote", "Notes Demo", "Safari", "Settings", "zeta"])
        #expect(model.hasLoaded)
        #expect(model.errorMessage == nil)
    }

    @Test func filtersByGroup() async {
        let model = AppsModel(session: base)
        await model.refresh()
        #expect(AppsModel.Filter.allCases.map(\.title) == ["All", "Developer", "Removable", "Apple"])
        model.filter = .developer
        #expect(model.visibleApps.map(\.bundleID) == ["com.example.Notes", "com.example.zeta"])
        model.filter = .removable
        #expect(model.visibleApps.map(\.bundleID) == ["com.apple.Keynote", "com.example.Notes", "com.example.zeta"])
        model.filter = .apple
        #expect(model.visibleApps.map(\.bundleID) == ["com.apple.Keynote", "com.apple.mobilesafari", "com.apple.Preferences"])
        model.filter = .all
        #expect(model.visibleApps.count == 5)
    }

    @Test func filtersUseWhatTheDeviceReports() async {
        base.setApps([
            // Developer even though the identifier is Apple's; not removable even though it isn't system.
            AppInfo(bundleID: "com.apple.dev", name: "Dev", isDeveloperApp: true),
            AppInfo(bundleID: "com.example.managed", name: "Managed", isRemovable: false),
            AppInfo(bundleID: "com.example.plain", name: "Plain"),
            AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", isSystemApp: true),
        ])
        let model = AppsModel(session: base)
        await model.refresh()
        model.filter = .developer
        #expect(model.visibleApps.map(\.bundleID) == ["com.apple.dev"])
        model.filter = .removable
        #expect(model.visibleApps.map(\.bundleID) == ["com.apple.dev", "com.example.plain"])
        model.filter = .apple
        #expect(model.visibleApps.map(\.bundleID) == ["com.apple.dev", "com.apple.mobilesafari"])
    }

    @Test func searchMatchesNameOrBundleIdentifierIgnoringCase() async {
        let model = AppsModel(session: base)
        await model.refresh()
        model.searchText = "NOTES"
        #expect(model.visibleApps.map(\.name) == ["Notes Demo"])
        model.searchText = "mobilesaf"
        #expect(model.visibleApps.map(\.name) == ["Safari"])
        model.searchText = "  com.apple  "
        model.filter = .developer
        #expect(model.visibleApps.isEmpty)
        model.searchText = ""
        #expect(model.visibleApps.count == 2)
    }

    @Test func launchReachesTheSessionAndRefreshes() async {
        let model = AppsModel(session: base)
        await model.refresh()
        let notes = try! #require(model.apps.first { $0.name == "Notes Demo" })
        base.setApps(model.apps + [AppInfo(bundleID: "com.example.New", name: "New")])
        await model.launch(notes)
        #expect(base.events.contains(.launch("com.example.Notes")))
        #expect(model.apps.contains { $0.bundleID == "com.example.New" })
        #expect(model.busyBundleIDs.isEmpty)
    }

    /// An agent on the same device must look again: see `PersonInput`.
    @Test func usingAnAppCountsAsThePersonsInput() async throws {
        // Counts are kept for the whole process, so this device is only this test's.
        let device = DeviceDescriptor(
            id: "TEST-APPS-USE", name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "fake")
        let session = FakeSession(device: device)
        session.setApps([AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", isDeveloperApp: true)])
        let model = AppsModel(session: session)
        await model.refresh()
        let notes = try #require(model.apps.first)
        #expect(PersonInput.shared.count(for: device.id) == 0)
        await model.launch(notes)
        #expect(PersonInput.shared.count(for: device.id) == 1)
        await model.terminate(notes)
        #expect(PersonInput.shared.count(for: device.id) == 2)

        let actions = AppActionsModel(session: session, store: InMemoryAppActionsStore())
        await actions.refresh()
        actions.linkText = "myapp://home"
        await actions.openLink()
        #expect(PersonInput.shared.count(for: device.id) == 3)
    }

    @Test func terminateReachesTheSessionAndRefreshes() async {
        let model = AppsModel(session: base)
        await model.refresh()
        let notes = try! #require(model.apps.first { $0.name == "Notes Demo" })
        base.setApps([])
        await model.terminate(notes)
        #expect(base.events.contains(.terminate("com.example.Notes")))
        #expect(model.apps.isEmpty)
    }

    @Test func uninstallRemovesTheApp() async {
        let model = AppsModel(session: base)
        await model.refresh()
        let zeta = try! #require(model.apps.first { $0.name == "zeta" })
        await model.uninstall(zeta)
        #expect(base.events.contains(.uninstall("com.example.zeta")))
        #expect(!model.apps.contains { $0.bundleID == "com.example.zeta" })
    }

    @Test func systemAppsAreNeverUninstalled() async {
        let model = AppsModel(session: base)
        await model.refresh()
        let safari = try! #require(model.apps.first { $0.name == "Safari" })
        await model.uninstall(safari)
        #expect(!base.events.contains(.uninstall("com.apple.mobilesafari")))
        #expect(model.errorMessage != nil)
        #expect(model.apps.contains { $0.bundleID == "com.apple.mobilesafari" })
    }

    @Test func downloadsAppDataIntoTheChosenFolder() async throws {
        let model = AppsModel(session: base)
        await model.refresh()
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let notes = try #require(model.apps.first { $0.name == "Notes Demo" })
        let package = try #require(await model.downloadAppData(notes, to: folder))
        #expect(package.pathExtension == "xcappdata")
        #expect(package.deletingLastPathComponent().standardizedFileURL == folder.standardizedFileURL)
        #expect(FileManager.default.fileExists(atPath: package.path(percentEncoded: false)))
        #expect(base.events.contains(.downloadAppData("com.example.Notes")))
        #expect(model.lastDownloads["com.example.Notes"] == package)
        #expect(model.hasAppDataContainer(notes))
        let safari = try #require(model.apps.first { $0.name == "Safari" })
        #expect(!model.hasAppDataContainer(safari))
    }

    @Test func installsFromAFileURLAndRefreshes() async {
        let model = AppsModel(session: base)
        await model.refresh()
        let url = URL(filePath: "/tmp/Recipes.ipa")
        let installed = await model.install(from: url)
        #expect(installed)
        #expect(base.events.contains(.install(url)))
        #expect(model.installState == .idle)
        #expect(model.apps.contains { $0.bundleID == "com.example.Recipes" })
    }

    @Test func acceptsOnlyAppFiles() async {
        let model = AppsModel(session: base)
        #expect(model.isInstallable(URL(filePath: "/tmp/A.IPA")))
        let installed = await model.install(from: URL(filePath: "/tmp/notes.txt"))
        #expect(!installed)
        guard case .failed = model.installState else {
            Issue.record("Expected a failure, got \(model.installState)")
            return
        }
        #expect(!base.events.contains { if case .install = $0 { true } else { false } })
    }

    @Test func showsTheInstallErrorAndCanDismissIt() async {
        let session = ScriptedSession(base: base)
        session.fail(.installApp, message: "Signature invalid.")
        let model = AppsModel(session: session)
        let installed = await model.install(from: URL(filePath: "/tmp/Recipes.ipa"))
        #expect(!installed)
        #expect(model.installState == .failed("Couldn’t install Recipes.ipa: Signature invalid."))
        model.dismissInstallError()
        #expect(model.installState == .idle)
    }

    @Test func reportsInstallingWhileTheInstallRuns() async {
        let session = ScriptedSession(base: base)
        session.delay(.installApp, by: .milliseconds(200))
        let model = AppsModel(session: session)
        let task = Task { await model.install(from: URL(filePath: "/tmp/Recipes.ipa")) }
        await waitUntil { model.installState == .installing("Recipes.ipa") }
        #expect(await task.value)
        #expect(model.installState == .idle)
    }

    @Test func actionFailuresAreShownAndTheListStillRefreshes() async {
        let session = ScriptedSession(base: base)
        session.fail(.launchApp, message: "Launch refused.")
        let model = AppsModel(session: session)
        await model.refresh()
        base.setApps([])
        await model.launch(AppInfo(bundleID: "com.example.Notes", name: "Notes Demo"))
        #expect(model.errorMessage == "Launch refused.")
        #expect(model.apps.isEmpty)
    }

    @Test func doesNothingWithoutTheAppsCapability() async {
        let session = ScriptedSession(base: base, capabilities: [.display])
        let model = AppsModel(session: session)
        #expect(!model.isSupported)
        #expect(!model.canDownloadAppData)
        await model.refresh()
        #expect(model.apps.isEmpty)
    }

    // MARK: Icons

    @Test func loadsIconsOnceAndCachesThem() async {
        let session = ScriptedSession(base: base)
        let model = AppsModel(session: session)
        await model.refresh()
        for app in model.apps { await model.loadIcon(for: app) }
        #expect(model.icons.count == 5)
        #expect(session.totalIconRequests == 5)
        await model.refresh()
        for app in model.apps { await model.loadIcon(for: app) }
        #expect(session.totalIconRequests == 5)
        #expect(model.errorMessage == nil)
    }

    @Test func aChangedVersionLoadsTheIconAgain() async {
        let session = ScriptedSession(base: base)
        let model = AppsModel(session: session)
        await model.refresh()
        for app in model.apps { await model.loadIcon(for: app) }
        base.setApps(model.apps.map {
            var app = $0
            if app.bundleID == "com.example.Notes" { app.version = "1.3" }
            return app
        })
        await model.refresh()
        for app in model.apps { await model.loadIcon(for: app) }
        #expect(session.iconRequestCount(for: "com.example.Notes") == 2)
        #expect(session.iconRequestCount(for: "com.example.zeta") == 1)
        #expect(session.totalIconRequests == 6)
    }

    @Test func aMissingIconLeavesThePlaceholderAndNoError() async {
        let session = ScriptedSession(base: base)
        session.withoutIcons(for: ["com.example.Notes"])
        let model = AppsModel(session: session)
        await model.refresh()
        for app in model.apps { await model.loadIcon(for: app) }
        #expect(model.icons["com.example.Notes"] == nil)
        #expect(model.icons["com.example.zeta"] != nil)
        #expect(model.errorMessage == nil)
        // A nil answer is cached too.
        for app in model.apps { await model.loadIcon(for: app) }
        #expect(session.iconRequestCount(for: "com.example.Notes") == 1)
    }

    @Test func aFailedIconLoadLeavesThePlaceholderAndNoError() async {
        let session = ScriptedSession(base: base)
        session.fail(.appIcon, message: "No icon service.")
        let model = AppsModel(session: session)
        await model.refresh()
        for app in model.apps { await model.loadIcon(for: app) }
        #expect(model.icons.isEmpty)
        #expect(model.errorMessage == nil)
        #expect(model.installState == .idle)
    }

    @Test func aCancelledIconLoadCanBeRequestedAgain() async {
        let session = ScriptedSession(base: base)
        session.delay(.appIcon, by: .seconds(3600))
        let model = AppsModel(session: session)
        await model.refresh()
        let notes = try! #require(model.apps.first { $0.name == "Notes Demo" })
        let task = Task { await model.loadIcon(for: notes) }
        await waitUntil { session.iconRequestCount(for: notes.bundleID) == 1 }
        task.cancel()
        await task.value
        #expect(model.icons.isEmpty)
        session.delay(.appIcon, by: .zero)
        await model.loadIcon(for: notes)
        #expect(model.icons[notes.bundleID] != nil)
    }

    @Test func loadsAFewIconsAtATime() async {
        let session = ScriptedSession(base: base)
        session.delay(.appIcon, by: .milliseconds(40))
        base.setApps((0..<12).map { AppInfo(bundleID: "com.example.app\($0)", name: "App \($0)", version: "1") })
        let model = AppsModel(session: session)
        await model.refresh()
        await withTaskGroup(of: Void.self) { group in
            for app in model.apps { group.addTask { await model.loadIcon(for: app) } }
        }
        #expect(model.icons.count == 12)
        #expect(session.maxConcurrentIconRequests <= AppsModel.maxConcurrentIconLoads)
        #expect(session.maxConcurrentIconRequests > 1)
    }

    // MARK: Replace app data

    private func makePackage() throws -> URL {
        let folder = try makeTemporaryFolder()
        let package = folder.appending(path: "Notes.xcappdata", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(
            at: package.appending(path: "AppData/Documents", directoryHint: .isDirectory),
            withIntermediateDirectories: true
        )
        return package
    }

    @Test func replacesAppDataWithTheChosenPackage() async throws {
        let model = AppsModel(session: base)
        await model.refresh()
        let package = try makePackage()
        defer { try? FileManager.default.removeItem(at: package.deletingLastPathComponent()) }
        let notes = try #require(model.apps.first { $0.name == "Notes Demo" })
        let replaced = await model.replaceAppData(notes, with: package)
        #expect(replaced)
        #expect(base.events.contains(.replaceAppData("com.example.Notes")))
        #expect(model.errorMessage == nil)
        #expect(model.busyBundleIDs.isEmpty)
    }

    @Test func replaceFailuresAreShown() async throws {
        let session = ScriptedSession(base: base)
        session.fail(.replaceAppData, message: "The container is locked.")
        let model = AppsModel(session: session)
        await model.refresh()
        let package = try makePackage()
        defer { try? FileManager.default.removeItem(at: package.deletingLastPathComponent()) }
        let notes = try #require(model.apps.first { $0.name == "Notes Demo" })
        let replaced = await model.replaceAppData(notes, with: package)
        #expect(!replaced)
        #expect(model.errorMessage == "The container is locked.")
        #expect(!base.events.contains(.replaceAppData("com.example.Notes")))
        #expect(model.busyBundleIDs.isEmpty)
    }

    @Test func replaceShowsProgressWhileItRuns() async throws {
        let session = ScriptedSession(base: base)
        session.delay(.replaceAppData, by: .milliseconds(200))
        let model = AppsModel(session: session)
        await model.refresh()
        let package = try makePackage()
        defer { try? FileManager.default.removeItem(at: package.deletingLastPathComponent()) }
        let notes = try #require(model.apps.first { $0.name == "Notes Demo" })
        let task = Task { await model.replaceAppData(notes, with: package) }
        await waitUntil { model.busyBundleIDs.contains(notes.bundleID) }
        #expect(await task.value)
        #expect(model.busyBundleIDs.isEmpty)
    }

    @Test func replaceRejectsOtherFilesAndNonDeveloperApps() async throws {
        let model = AppsModel(session: base)
        await model.refresh()
        let notes = try #require(model.apps.first { $0.name == "Notes Demo" })
        #expect(!(await model.replaceAppData(notes, with: URL(filePath: "/tmp/Notes.zip"))))
        #expect(model.errorMessage != nil)
        model.errorMessage = nil
        let keynote = try #require(model.apps.first { $0.name == "Keynote" })
        let package = try makePackage()
        defer { try? FileManager.default.removeItem(at: package.deletingLastPathComponent()) }
        #expect(!(await model.replaceAppData(keynote, with: package)))
        #expect(model.errorMessage != nil)
        #expect(!base.events.contains { if case .replaceAppData = $0 { true } else { false } })
    }

    @Test func replaceStartsWhereTheLastDownloadWent() async throws {
        let model = AppsModel(session: base)
        await model.refresh()
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let notes = try #require(model.apps.first { $0.name == "Notes Demo" })
        #expect(model.replaceStartDirectory(for: notes) == nil)
        await model.downloadAppData(notes, to: folder)
        #expect(model.replaceStartDirectory(for: notes)?.standardizedFileURL == folder.standardizedFileURL)
    }

    @Test func appDataSubmenuIsOfferedOnlyForDeveloperApps() async throws {
        let model = AppsModel(session: base)
        await model.refresh()
        let offered = model.apps.filter(model.hasAppDataContainer).map(\.bundleID)
        #expect(offered == ["com.example.Notes", "com.example.zeta"])
        let limited = AppsModel(session: ScriptedSession(base: base, capabilities: [.apps]))
        await limited.refresh()
        #expect(!limited.apps.contains(where: limited.hasAppDataContainer))
    }
}
