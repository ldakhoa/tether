import Foundation
import SwiftUI
import Testing
import TetherCore
@testable import Tether

private func scratchDefaults(_ name: String = #function) -> UserDefaults {
    let suite = "AppShellTests-\(name)-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defaults.removePersistentDomain(forName: suite)
    return defaults
}

// MARK: Move to Applications

struct MoveToApplicationsDecisionTests {
    // Only URLs: nothing here is read from or written to disk.
    private let home = URL(filePath: "/Users/someone", directoryHint: .isDirectory)
    private var system: URL { URL(filePath: "/Applications", directoryHint: .isDirectory) }
    private var user: URL { home.appending(path: "Applications", directoryHint: .isDirectory) }

    private func context(
        _ bundle: URL, writable: Bool = true, development: Bool = false, suppressed: Bool = false
    ) -> MoveToApplications.Context {
        MoveToApplications.Context(
            bundleURL: bundle, systemApplications: system, userApplications: user,
            canWriteSystemApplications: writable, isDevelopment: development, isSuppressed: suppressed
        )
    }

    @Test func staysInEitherApplicationsFolder() {
        #expect(MoveToApplications.decide(context(system.appending(path: "Tether.app"))) == .stay)
        #expect(MoveToApplications.decide(context(system.appending(path: "Developer/Tether.app"))) == .stay)
        #expect(MoveToApplications.decide(context(user.appending(path: "Tether.app"))) == .stay)
    }

    @Test func offersToMoveFromDownloads() {
        let bundle = home.appending(path: "Downloads/Tether.app")
        #expect(MoveToApplications.decide(context(bundle)) == .offer(destination: system.appending(path: "Tether.app", directoryHint: .isDirectory)))
        // Without write access to /Applications it goes to ~/Applications, never asking for a password.
        #expect(MoveToApplications.decide(context(bundle, writable: false)) == .offer(destination: user.appending(path: "Tether.app", directoryHint: .isDirectory)))
    }

    @Test func aFolderNamedLikeApplicationsIsNotIt() {
        let bundle = home.appending(path: "Downloads/Applications Old/Tether.app")
        #expect(MoveToApplications.decide(context(bundle)) != .stay)
        let lookalike = URL(filePath: "/ApplicationsBackup/Tether.app")
        #expect(MoveToApplications.decide(context(lookalike)) != .stay)
    }

    @Test func neverOffersForBuildProducts() {
        let derived = home.appending(path: "Library/Developer/Xcode/DerivedData/Tether-abc/Build/Products/Release/Tether.app")
        #expect(MoveToApplications.decide(context(derived)) == .stay)
        let projectBuild = home.appending(path: "code/tether/Derived/Build/Products/Debug/Tether.app")
        #expect(MoveToApplications.decide(context(projectBuild)) == .stay)
        let index = home.appending(path: "x/Index.noindex/Build/Tether.app")
        #expect(MoveToApplications.decide(context(index)) == .stay)
    }

    @Test func translocatedAsksToMoveInFinder() {
        let bundle = URL(filePath: "/private/var/folders/xy/T/AppTranslocation/1234-5678/d/Tether.app")
        #expect(MoveToApplications.decide(context(bundle)) == .moveInFinder)
    }

    @Test func debugTestAndDemoLaunchesAndSuppressionNeverOffer() {
        let bundle = home.appending(path: "Downloads/Tether.app")
        #expect(MoveToApplications.decide(context(bundle, development: true)) == .stay)
        #expect(MoveToApplications.decide(context(bundle, suppressed: true)) == .stay)
        let translocated = URL(filePath: "/private/var/folders/T/AppTranslocation/1/d/Tether.app")
        #expect(MoveToApplications.decide(context(translocated, suppressed: true)) == .stay)
    }

    @Test func developmentLaunchOptions() {
        let plain = LaunchOptions(arguments: ["Tether"], environment: [:])
        // This test runs in a debug build, so the build alone makes it development.
        #expect(MoveToApplications.isDevelopmentLaunch(plain, arguments: ["Tether"]))
        #expect(MoveToApplications.isDevelopmentLaunch(.current))
        let demo = LaunchOptions(arguments: ["Tether", "--demo"], environment: [:])
        #expect(demo.usesDemo && MoveToApplications.isDevelopmentLaunch(demo, arguments: ["Tether", "--demo"]))
    }
}

/// Records the steps instead of touching files.
@MainActor
private final class FakeBundleMover: AppBundleMover {
    var existing: Set<URL> = []
    var failCopy = false
    var failTrash: Set<URL> = []
    private(set) var steps: [String] = []

    struct Failure: Error {}

    func itemExists(at url: URL) -> Bool { existing.contains(url) }
    func createFolder(at url: URL) throws { steps.append("folder \(url.lastPathComponent)") }
    func copyItem(at source: URL, to destination: URL) throws {
        if failCopy { throw Failure() }
        steps.append("copy \(source.path) -> \(destination.path)")
    }
    func trashItem(at url: URL) throws {
        if failTrash.contains(url) { throw Failure() }
        steps.append("trash \(url.path)")
    }
    func relaunch(at url: URL) throws { steps.append("relaunch \(url.path)") }
    func quit() { steps.append("quit") }
}

@MainActor
struct MoveToApplicationsFlowTests {
    private let source = URL(filePath: "/Users/someone/Downloads/Tether.app", directoryHint: .isDirectory)
    private let destination = URL(filePath: "/Applications/Tether.app", directoryHint: .isDirectory)

    private var context: MoveToApplications.Context {
        MoveToApplications.Context(
            bundleURL: source,
            systemApplications: URL(filePath: "/Applications", directoryHint: .isDirectory),
            userApplications: URL(filePath: "/Users/someone/Applications", directoryHint: .isDirectory),
            canWriteSystemApplications: true, isDevelopment: false, isSuppressed: false
        )
    }

    @Test func movingCopiesTrashesTheOldCopyRelaunchesAndQuits() throws {
        let mover = FakeBundleMover()
        try MoveToApplications.move(from: source, to: destination, with: mover)
        #expect(mover.steps == [
            "folder Applications",
            "copy \(source.path) -> \(destination.path)",
            "trash \(source.path)",
            "relaunch \(destination.path)",
            "quit",
        ])
    }

    @Test func anOlderCopyAtTheDestinationGoesToTheTrashFirst() throws {
        let mover = FakeBundleMover()
        mover.existing = [destination]
        try MoveToApplications.move(from: source, to: destination, with: mover)
        #expect(mover.steps.first == "trash \(destination.path)")
        #expect(mover.steps.last == "quit")
    }

    @Test func aFailedCopyLeavesTheAppRunning() {
        let mover = FakeBundleMover()
        mover.failCopy = true
        #expect(throws: FakeBundleMover.Failure.self) { try MoveToApplications.move(from: source, to: destination, with: mover) }
        #expect(!mover.steps.contains("quit"))
        #expect(!mover.steps.contains { $0.hasPrefix("trash") })
    }

    @Test func anOldCopyThatCannotBeTrashedStillRelaunches() throws {
        let mover = FakeBundleMover()
        mover.failTrash = [source]
        try MoveToApplications.move(from: source, to: destination, with: mover)
        #expect(mover.steps.suffix(2) == ["relaunch \(destination.path)", "quit"])
    }

    @Test func theFlowAsksMovesAndRemembersSuppression() {
        let defaults = scratchDefaults()
        let mover = FakeBundleMover()
        var asked: [MoveToApplications.Decision] = []
        let flow = MoveToApplicationsFlow(
            defaults: defaults, mover: mover,
            ask: { asked.append($0); return MoveToApplicationsAnswer(moves: true, suppress: false) },
            report: { _ in Issue.record("no failure expected") }
        )
        flow.run(context)
        #expect(asked == [.offer(destination: destination)])
        #expect(mover.steps.last == "quit")
        #expect(!defaults.bool(forKey: Preferences.suppressMoveToApplications))
    }

    @Test func doNotMoveWithSuppressionIsRememberedAndNotAskedAgain() {
        let defaults = scratchDefaults()
        let mover = FakeBundleMover()
        var asks = 0
        let flow = MoveToApplicationsFlow(
            defaults: defaults, mover: mover,
            ask: { _ in asks += 1; return MoveToApplicationsAnswer(moves: false, suppress: true) },
            report: { _ in }
        )
        flow.run(context)
        #expect(mover.steps.isEmpty)
        #expect(defaults.bool(forKey: Preferences.suppressMoveToApplications))
        var next = context
        next.isSuppressed = defaults.bool(forKey: Preferences.suppressMoveToApplications)
        #expect(flow.run(next) == .stay)
        #expect(asks == 1)
    }

    @Test func aFailedMoveIsReported() {
        let mover = FakeBundleMover()
        mover.failCopy = true
        var reported = 0
        let flow = MoveToApplicationsFlow(
            defaults: scratchDefaults(), mover: mover,
            ask: { _ in MoveToApplicationsAnswer(moves: true, suppress: false) },
            report: { _ in reported += 1 }
        )
        flow.run(context)
        #expect(reported == 1)
    }

    @Test func translocatedNeverMoves() {
        let mover = FakeBundleMover()
        var translocated = context
        translocated.bundleURL = URL(filePath: "/private/var/folders/T/AppTranslocation/1/d/Tether.app")
        let flow = MoveToApplicationsFlow(
            defaults: scratchDefaults(), mover: mover,
            ask: { _ in MoveToApplicationsAnswer(moves: true, suppress: false) },
            report: { _ in }
        )
        #expect(flow.run(translocated) == .moveInFinder)
        #expect(mover.steps.isEmpty)
    }
}

// MARK: Open at Login

@MainActor
struct LoginItemTests {
    @Test func theSwitchFollowsTheService() {
        let service = FakeLoginItemService()
        let model = LoginItemModel(service: service)
        #expect(!model.isOn)
        model.setOn(true)
        #expect(model.status == .enabled && model.isOn && !model.needsApproval)
        model.setOn(false)
        #expect(model.status == .disabled && !model.isOn)
    }

    @Test func approvalNeededKeepsTheSwitchOnAndOffersSystemSettings() {
        let service = FakeLoginItemService()
        service.registersAsRequiringApproval = true
        let model = LoginItemModel(service: service)
        model.setOn(true)
        #expect(model.isOn && model.needsApproval)
        model.openSystemSettings()
        #expect(service.openedSystemSettings == 1)
    }

    @Test func refreshReadsAChangeMadeInSystemSettings() {
        let service = FakeLoginItemService(status: .enabled)
        let model = LoginItemModel(service: service)
        service.status = .requiresApproval
        #expect(!model.needsApproval)
        model.refresh()
        #expect(model.needsApproval)
    }

    @Test func aFailureIsShownAndTheStateStaysTrue() {
        struct Refused: LocalizedError { var errorDescription: String? { "Operation not permitted" } }
        let service = FakeLoginItemService()
        service.failure = Refused()
        let model = LoginItemModel(service: service)
        model.setOn(true)
        #expect(!model.isOn)
        #expect(model.errorMessage == "Operation not permitted")
    }

    @Test func theDemoAndTestsNeverUseTheRealService() {
        #expect(AppEnvironment.demo().loginItems is FakeLoginItemService)
    }
}

// MARK: Advanced

@MainActor
struct BuildCacheTests {
    private func temporaryFolder() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appending(path: "BuildCacheTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    @Test func theFolderIsTheOneTheBuilderUses() {
        let caches = URL(filePath: "/Users/a/Library/Caches", directoryHint: .isDirectory)
        #expect(BuildCache.folder(for: .release, caches: caches).path(percentEncoded: false) == "/Users/a/Library/Caches/dev.tether.Tether/Builds/")
        // The test host is the Debug app, which builds in its own folder.
        #expect(BuildCache.defaultFolder.path(percentEncoded: false).hasSuffix("/Library/Caches/dev.tether.Tether.debug/Builds/"))
        // The test host's environment never points at it.
        #expect(AppEnvironment.demo().buildCacheFolder != BuildCache.defaultFolder)
    }

    @Test func sizeAndClear() async throws {
        let folder = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let project = folder.appending(path: "App-1234/Build", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try Data(repeating: 7, count: 300_000).write(to: project.appending(path: "a.o"))
        try Data(repeating: 1, count: 10_000).write(to: folder.appending(path: "info.plist"))

        let model = BuildCacheModel(folder: folder)
        #expect(model.size == nil)
        #expect(model.sizeText == "Calculating…")
        await model.refresh()
        let size = try #require(model.size)
        #expect(size >= 310_000)
        #expect(model.sizeText != "Calculating…")

        await model.clear()
        #expect(model.size == 0)
        #expect(model.errorMessage == nil)
        // The folder stays; only what is in it goes.
        #expect(FileManager.default.fileExists(atPath: folder.path(percentEncoded: false)))
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path(percentEncoded: false)).isEmpty)
    }

    @Test func aMissingFolderIsEmpty() async {
        let model = BuildCacheModel(folder: FileManager.default.temporaryDirectory.appending(path: "Missing-\(UUID().uuidString)"))
        await model.refresh()
        #expect(model.size == 0)
        await model.clear()
        #expect(model.errorMessage == nil)
    }

    @Test func resetWarningsBringsBackTheMoveOffer() {
        let defaults = scratchDefaults()
        #expect(!Preferences.hasSuppressedWarnings(in: defaults))
        defaults.set(true, forKey: Preferences.suppressMoveToApplications)
        #expect(Preferences.hasSuppressedWarnings(in: defaults))
        Preferences.resetWarnings(in: defaults)
        #expect(!Preferences.hasSuppressedWarnings(in: defaults))
        #expect(defaults.object(forKey: Preferences.suppressMoveToApplications) == nil)
    }

    @Test func advancedIsTheLastPaneAndSearchable() {
        #expect(SettingsPane.allCases.last == .advanced)
        #expect(SettingsPane(identifier: "advanced") == .advanced)
        var navigation = SettingsNavigation()
        navigation.search("build cache")
        #expect(navigation.visiblePanes == [.advanced])
        navigation.search("reset warnings")
        #expect(navigation.visiblePanes == [.advanced])
        navigation.search("diagnostics")
        #expect(navigation.visiblePanes == [.advanced])
        navigation.search("login")
        #expect(navigation.visiblePanes == [.general])
        navigation.search("removed devices")
        #expect(navigation.visiblePanes == [.simulators])
    }
}

// MARK: Remove from List

@MainActor
struct HiddenDeviceTests {
    private func device(_ id: String, _ name: String, kind: DeviceKind = .simulator, state: DeviceState = .shutdown) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: name, kind: kind, platform: kind == .emulator ? .android : .iOS,
            osVersion: "26.0", modelName: "Model", state: state, backendID: "test"
        )
    }

    private func listed(_ model: DeviceListModel) -> [String] {
        model.sections.flatMap(\.devices).map(\.id.rawValue).sorted()
    }

    @Test func hideAndRestore() {
        let model = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
        model.apply([device("a", "Alpha"), device("b", "Beta", kind: .emulator), device("c", "Gamma")])
        model.hide("a")
        model.hide("b")
        #expect(listed(model) == ["c"])
        #expect(model.hiddenDevices.map(\.name) == ["Alpha", "Beta"])
        #expect(!model.canHide(model.device("a")!))
        // Still known: agents and Settings see it.
        #expect(model.device("a") != nil)
        model.restore("a")
        #expect(listed(model) == ["a", "c"])
        #expect(model.hiddenDevices.map(\.name) == ["Beta"])
    }

    @Test func realDevicesCannotBeHidden() {
        let model = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
        let phone = device("p", "My iPhone", kind: .physical, state: .booted)
        model.apply([phone])
        #expect(!model.canHide(phone))
        model.hide("p")
        #expect(model.hiddenIDs.isEmpty)
        #expect(listed(model) == ["p"])
    }

    @Test func aHiddenDeviceShowsWhileItRuns() {
        let model = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
        model.apply([device("a", "Alpha"), device("c", "Gamma")])
        model.hide("a")
        #expect(listed(model) == ["c"])
        // An agent starts it.
        model.apply([device("a", "Alpha", state: .booting), device("c", "Gamma")])
        #expect(listed(model) == ["a", "c"])
        model.apply([device("a", "Alpha", state: .booted), device("c", "Gamma")])
        #expect(listed(model) == ["a", "c"])
        // Shut down: hidden again, and still listed in Settings.
        model.apply([device("a", "Alpha"), device("c", "Gamma")])
        #expect(listed(model) == ["c"])
        #expect(model.hiddenDevices.map(\.name) == ["Alpha"])
    }

    @Test func hidingTheSelectedDeviceSelectsAnother() {
        let model = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
        model.apply([device("a", "Alpha"), device("c", "Gamma")])
        model.selection = "a"
        model.hide("a")
        #expect(model.selection == "c")
    }

    @Test func hiddenIDsAreKeptInThePreferences() {
        let defaults = scratchDefaults()
        let first = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults)
        first.apply([device("a", "Alpha"), device("c", "Gamma")])
        first.hide("a")
        #expect(defaults.stringArray(forKey: Preferences.hiddenDevices) == ["a"])
        let next = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults)
        next.apply([device("a", "Alpha"), device("c", "Gamma")])
        #expect(listed(next) == ["c"])
        next.restore("a")
        #expect(defaults.stringArray(forKey: Preferences.hiddenDevices) == [])
    }
}

// MARK: Inspector shortcut

struct InspectorShortcutTests {
    @Test func optionCommandZeroTogglesTheInspector() {
        #expect(InspectorShortcut.toggle == KeyboardShortcut("0", modifiers: [.command, .option]))
        #expect(InspectorShortcut.toggleSymbols == "⌥⌘0")
    }

    @Test func tabsUseOptionCommandOneToNine() {
        let shortcuts = InspectorTab.allCases.indices.compactMap(InspectorShortcut.tab(at:))
        #expect(shortcuts.count == min(9, InspectorTab.allCases.count))
        #expect(shortcuts.first == KeyboardShortcut("1", modifiers: [.command, .option]))
        #expect(!shortcuts.contains(InspectorShortcut.toggle))
        #expect(Set(shortcuts).count == shortcuts.count)
        #expect(InspectorShortcut.tab(at: 9) == nil)
    }
}
