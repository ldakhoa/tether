import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct AppActionsModelTests {
    let base = makeFakeSession()
    let store = InMemoryAppActionsStore()

    init() {
        base.setApps([
            AppInfo(bundleID: "com.example.zeta", name: "Zeta", isDeveloperApp: true),
            AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", isSystemApp: true),
            AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", isDeveloperApp: true),
            AppInfo(bundleID: "com.example.plain", name: "Plain"),
        ])
    }

    private func makeModel(
        _ session: FakeAppActionsSession? = nil,
        appActions: AppActionKinds = .all
    ) async -> (AppActionsModel, FakeAppActionsSession) {
        let session = session ?? FakeAppActionsSession(base: base, appActions: appActions)
        let model = AppActionsModel(session: session, store: store)
        model.now = { Date(timeIntervalSince1970: 0) }
        await model.refresh()
        return (model, session)
    }

    // MARK: Target app

    @Test func defaultTargetIsTheFirstDeveloperAppByName() async {
        let (model, _) = await makeModel()
        #expect(model.targetApp?.bundleID == "com.example.Notes")
        #expect(model.apps.map(\.name) == ["Notes Demo", "Zeta", "Plain", "Safari"])
        #expect(model.developerApps.map(\.name) == ["Notes Demo", "Zeta"])
    }

    @Test func defaultTargetIsTheForegroundDeveloperApp() async throws {
        try await base.launchApp(bundleID: "com.example.zeta", options: AppLaunchOptions())
        let (model, _) = await makeModel()
        #expect(model.targetApp?.bundleID == "com.example.zeta")
    }

    @Test func foregroundAppThatIsNotADeveloperAppIsNotTheDefault() async throws {
        try await base.launchApp(bundleID: "com.apple.mobilesafari", options: AppLaunchOptions())
        let (model, _) = await makeModel()
        #expect(model.targetApp?.bundleID == "com.example.Notes")
    }

    @Test func noDeveloperAppsMeansNoTarget() {
        let apps = [AppInfo(bundleID: "com.apple.Maps", name: "Maps", isSystemApp: true)]
        #expect(AppActionsModel.defaultTarget(in: apps, foreground: apps[0]) == nil)
    }

    @Test func targetChoiceIsRememberedPerDevice() async {
        let (model, _) = await makeModel()
        model.selectTarget("com.example.zeta")
        #expect(store.values[base.device.id]?.targetBundleID == "com.example.zeta")
        // An app that isn't installed is ignored.
        model.selectTarget("com.example.missing")
        #expect(model.targetApp?.bundleID == "com.example.zeta")

        let (again, _) = await makeModel()
        #expect(again.targetApp?.bundleID == "com.example.zeta")
    }

    @Test func rememberedTargetThatIsGoneFallsBackToTheDefault() async {
        store.save(RememberedAppActions(targetBundleID: "com.example.gone"), for: base.device.id)
        let (model, _) = await makeModel()
        #expect(model.targetApp?.bundleID == "com.example.Notes")
    }

    @Test func appListFailureIsShown() async {
        let session = FakeAppActionsSession(base: base)
        session.fail(.installedApps, message: "No apps for you.")
        let (model, _) = await makeModel(session)
        #expect(model.appsError == "No apps for you.")
        #expect(model.targetApp == nil)
        #expect(!model.canSendPush)
        #expect(!model.canRelaunch)
    }

    // MARK: Push

    @Test func sendIsDisabledWhileThePayloadHasAProblem() async {
        let (model, session) = await makeModel()
        #expect(model.payloadText == PushPayload.example)
        #expect(model.payloadProblem == nil)
        #expect(model.canSendPush)

        model.payloadText = "{ \"aps\": "
        guard case .notJSON = model.payloadProblem else {
            Issue.record("Expected notJSON, got \(String(describing: model.payloadProblem))")
            return
        }
        #expect(!model.canSendPush)
        model.payloadText = "[1, 2]"
        #expect(model.payloadProblem == .notAnObject)
        model.payloadText = #"{"alert": "hi"}"#
        #expect(model.payloadProblem == .missingAPS)
        #expect(model.payloadProblem?.localizedDescription == "The payload needs an \"aps\" object at the top level.")
        await model.sendPush()
        #expect(session.calls == [.readStatusBar])
        #expect(model.status(of: .push) == nil)
    }

    @Test func sendReachesTheSessionWithThePayloadAndTarget() async {
        let (model, session) = await makeModel()
        model.payloadText = #"{"aps":{"badge":3}}"#
        await model.sendPush()
        #expect(session.calls.contains(.sendPush(payload: Data(#"{"aps":{"badge":3}}"#.utf8), bundleID: "com.example.Notes")))
        guard case .succeeded(let message) = model.status(of: .push) else {
            Issue.record("Expected success")
            return
        }
        #expect(message.hasPrefix("Sent to Notes Demo · "))
    }

    @Test func sendFailureIsReported() async {
        let session = FakeAppActionsSession(base: base)
        session.fail(.sendPush, message: "The app isn’t running.")
        let (model, _) = await makeModel(session)
        await model.sendPush()
        #expect(model.status(of: .push) == .failed("The app isn’t running."))
        model.dismissStatus(of: .push)
        #expect(model.status(of: .push) == nil)
    }

    @Test func pushShowsRunningWhileItSends() async {
        let session = FakeAppActionsSession(base: base)
        session.delay(.sendPush, by: .milliseconds(300))
        let (model, _) = await makeModel(session)
        let task = Task { await model.sendPush() }
        await waitUntil { model.isRunning(.push) }
        #expect(!model.canSendPush)
        await task.value
        #expect(!model.isRunning(.push))
    }

    @Test func savedPayloadsRoundTrip() async {
        let (model, _) = await makeModel()
        model.payloadText = #"{"aps":{"badge":1}}"#
        model.savePayload(named: " Badge ")
        model.payloadText = #"{"aps":{"badge":2}}"#
        model.savePayload(named: "Badge")
        model.savePayload(named: "Another")
        #expect(store.payloads.map(\.name) == ["Another", "Badge"])
        #expect(store.payloads.last?.json == #"{"aps":{"badge":2}}"#)

        let (again, _) = await makeModel()
        #expect(again.savedPayloads.map(\.name) == ["Another", "Badge"])
        again.loadPayload(again.savedPayloads[1])
        #expect(again.payloadText == #"{"aps":{"badge":2}}"#)
        again.deletePayload(again.savedPayloads[0])
        #expect(store.payloads.map(\.name) == ["Badge"])
    }

    @Test func payloadFileSelectsTheAppItNames() async throws {
        let (model, _) = await makeModel()
        let folder = try makeTemporaryFolder()
        let file = folder.appending(path: "zeta.apns")
        let json = #"{"Simulator Target Bundle": "com.example.zeta", "aps": {"alert": "Hi"}}"#
        try Data(json.utf8).write(to: file)
        model.openPayloadFile(at: file)
        #expect(model.payloadText == json)
        #expect(model.targetApp?.bundleID == "com.example.zeta")
        #expect(model.payloadProblem == nil)

        // A file naming an app that isn't installed keeps the target.
        let other = folder.appending(path: "other.json")
        try Data(#"{"Simulator Target Bundle": "com.example.none", "aps": {}}"#.utf8).write(to: other)
        model.openPayloadFile(at: other)
        #expect(model.targetApp?.bundleID == "com.example.zeta")
    }

    @Test func payloadFileWithTheWrongExtensionIsRefused() async throws {
        let (model, _) = await makeModel()
        model.openPayloadFile(at: URL(filePath: "/tmp/payload.txt"))
        #expect(model.status(of: .push) == .failed("payload.txt isn’t a payload file. Choose a .json or .apns file."))
        #expect(model.payloadText == PushPayload.example)
    }

    // MARK: Deep links

    @Test func placeholdersAreParsedInOrderOnce() {
        #expect(DeepLinkTemplate.placeholders(in: "myapp://product/{id}?ref={source}&again={id}") == ["id", "source"])
        #expect(DeepLinkTemplate.placeholders(in: "myapp://plain") == [])
        #expect(DeepLinkTemplate.placeholders(in: "myapp://{not valid}/{ok_1-2}") == ["ok_1-2"])
    }

    @Test func substitutionPercentEncodesValues() {
        let result = DeepLinkTemplate.substitute(
            "myapp://product/{id}?q={query}",
            values: ["id": "a/b?c#d", "query": "café & crème"]
        )
        #expect(result == "myapp://product/a%2Fb%3Fc%23d?q=caf%C3%A9%20%26%20cr%C3%A8me")
        #expect(DeepLinkTemplate.substitute("x://{missing}", values: [:]) == "x://{missing}")
    }

    @Test func openingALinkFillsItsPlaceholders() async {
        let (model, session) = await makeModel()
        model.linkText = "myapp://product/{id}"
        #expect(model.linkPlaceholders == ["id"])
        #expect(model.linkProblem == "Fill in {id}.")
        #expect(!model.canOpenLink)
        model.placeholderValues["id"] = "4 2"
        #expect(model.linkProblem == nil)
        await model.openLink()
        #expect(session.calls == [.readStatusBar, .openURL(URL(string: "myapp://product/4%202")!)])
        #expect(model.status(of: .deepLink) == .succeeded("Opened · \(Date(timeIntervalSince1970: 0).formatted(date: .omitted, time: .shortened))"))
    }

    @Test func linkWithoutASchemeIsAProblem() async {
        let (model, _) = await makeModel()
        model.linkText = "product/42"
        #expect(model.linkProblem == "Enter a URL with a scheme, such as myapp://path.")
        #expect(!model.canOpenLink)
    }

    @Test func openFailureIsReported() async {
        let session = FakeAppActionsSession(base: base)
        session.fail(.openURL, message: "No app handles myapp.")
        let (model, _) = await makeModel(session)
        model.linkText = "myapp://home"
        await model.openLink()
        #expect(model.status(of: .deepLink) == .failed("No app handles myapp."))
    }

    @Test func savedLinksRoundTripAndOpen() async {
        let (model, session) = await makeModel()
        model.linkText = "myapp://product/{id}"
        model.saveLink(named: "Product")
        model.linkText = "myapp://settings"
        model.saveLink(named: "Settings")
        #expect(store.links == [
            SavedDeepLink(name: "Product", url: "myapp://product/{id}"),
            SavedDeepLink(name: "Settings", url: "myapp://settings"),
        ])
        let (again, _) = await makeModel()
        #expect(again.savedLinks.count == 2)

        // A link with an empty placeholder goes in the field but doesn't open.
        await model.openSavedLink(model.savedLinks[0])
        #expect(model.linkText == "myapp://product/{id}")
        #expect(!session.calls.contains(.openURL(URL(string: "myapp://product/")!)))
        await model.openSavedLink(model.savedLinks[1])
        #expect(session.calls.last == .openURL(URL(string: "myapp://settings")!))
        model.deleteLink(model.savedLinks[0])
        #expect(store.links.map(\.name) == ["Settings"])
    }

    // MARK: Permissions

    @Test func permissionChangesReachTheSession() async {
        let (model, session) = await makeModel()
        model.privacyService = .photosAdd
        await model.changePermission(.grant)
        model.privacyService = .locationAlways
        await model.changePermission(.reset)
        #expect(session.calls.suffix(2) == [
            .changePermission(.grant, .photosAdd, bundleID: "com.example.Notes"),
            .changePermission(.reset, .locationAlways, bundleID: "com.example.Notes"),
        ])
        guard case .succeeded(let message) = model.status(of: .permission) else {
            Issue.record("Expected success")
            return
        }
        #expect(message.hasPrefix("Reset Location (Always) for Notes Demo"))
        #expect(PrivacyService.photosAdd.title == "Photos (Add Only)")
    }

    @Test func recordedPermissionDecisionsRefreshAfterGrantAndReset() async {
        let (model, _) = await makeModel()
        await model.loadPermissions()
        #expect(model.permissionEntries == [])
        model.privacyService = .notificationsCritical
        await model.changePermission(.grant)
        #expect(model.permissionEntries == [
            AppPermissionEntry(bundleID: "com.example.Notes", service: .notificationsCritical, authorization: "granted")
        ])
        await model.changePermission(.reset)
        #expect(model.permissionEntries == [])
    }

    @Test func permissionFailureIsReported() async {
        let session = FakeAppActionsSession(base: base)
        session.fail(.changePermission, message: "Denied.")
        let (model, _) = await makeModel(session)
        await model.changePermission(.revoke)
        #expect(model.status(of: .permission) == .failed("Denied."))
    }

    // MARK: Status bar

    @Test func statusBarLoadsOnRefresh() async {
        let session = FakeAppActionsSession(base: base)
        session.statusBar = StatusBarOverride(time: "10:00", wifiMode: .searching, operatorName: "Carrier")
        let (model, _) = await makeModel(session)
        #expect(model.statusBarFields.time == "10:00")
        #expect(model.statusBarFields.wifi == .searching)
        #expect(model.statusBarFields.cellular == .real)
        #expect(model.statusBarFields.carrier == .custom)
        #expect(model.statusBarFields.carrierName == "Carrier")
    }

    @Test func cleanAppliesTheCleanOverride() async {
        let (model, session) = await makeModel()
        await model.applyCleanStatusBar()
        #expect(session.calls.last == .setStatusBar(.clean))
        #expect(StatusBarFields(.clean).override == .clean)
    }

    @Test func applySendsExactlyWhatTheFieldsShow() async {
        let (model, session) = await makeModel()
        model.statusBarFields.time = " 9:30 "
        model.statusBarFields.cellular = .bars(2)
        model.statusBarFields.carrier = .none
        model.statusBarFields.batteryLevel = "40"
        await model.applyStatusBar()
        #expect(session.calls.last == .setStatusBar(StatusBarOverride(
            time: "9:30", cellularMode: .active, cellularBars: 2, operatorName: "", batteryLevel: 40
        )))
    }

    @Test func applyWithNothingOverriddenRemovesTheOverride() async {
        let (model, session) = await makeModel()
        await model.applyStatusBar()
        #expect(session.calls.last == .setStatusBar(nil))
    }

    @Test func invalidBatteryLevelBlocksApply() async {
        let (model, session) = await makeModel()
        model.statusBarFields.batteryLevel = "140"
        #expect(model.statusBarFields.problem == "The battery level must be a whole number from 0 to 100.")
        #expect(!model.canApplyStatusBar)
        await model.applyStatusBar()
        #expect(session.calls == [.readStatusBar])
    }

    @Test func resetRemovesEveryOverrideAndClearsTheFields() async {
        let session = FakeAppActionsSession(base: base)
        session.statusBar = .clean
        let (model, _) = await makeModel(session)
        await model.resetStatusBar()
        #expect(session.calls.last == .setStatusBar(nil))
        #expect(model.statusBarFields == StatusBarFields())
        #expect(session.statusBar == nil)
    }

    @Test func statusBarFailureIsReported() async {
        let session = FakeAppActionsSession(base: base)
        session.fail(.setStatusBar, message: "Nope.")
        let (model, _) = await makeModel(session)
        await model.applyCleanStatusBar()
        #expect(model.status(of: .statusBar) == .failed("Nope."))
    }

    // MARK: Relaunch

    @Test func relaunchPassesTheOverrides() async {
        let (model, session) = await makeModel()
        model.useLocale(LocaleChoice.common.first { $0.language == "fr" })
        model.timeZone = "europe/paris"
        #expect(model.timeZoneProblem == nil)
        await model.relaunch()
        let expected = LaunchOverrides(language: "fr", locale: "fr_FR", timeZone: "Europe/Paris").relaunchOptions
        #expect(session.calls.last == .launchApp(bundleID: "com.example.Notes", options: expected))
        #expect(expected.terminateRunning)
        guard case .succeeded(let message) = model.status(of: .relaunch) else {
            Issue.record("Expected success")
            return
        }
        #expect(message.hasPrefix("Relaunched Notes Demo"))
        #expect(store.values[base.device.id]?.launchOverrides == LaunchOverrides(language: "fr", locale: "fr_FR", timeZone: "Europe/Paris"))

        let (again, _) = await makeModel()
        #expect(again.localeChoice?.locale == "fr_FR")
        #expect(again.timeZone == "Europe/Paris")
    }

    @Test func unknownTimeZoneBlocksRelaunch() async {
        let (model, session) = await makeModel()
        model.timeZone = "Mars/Olympus"
        #expect(model.timeZoneProblem == "“Mars/Olympus” isn’t a time zone. Use a name such as Europe/Paris.")
        #expect(!model.canRelaunch)
        await model.relaunch()
        #expect(!session.calls.contains { if case .launchApp = $0 { true } else { false } })
    }

    @Test func relaunchFailureIsReported() async {
        let session = FakeAppActionsSession(base: base)
        session.fail(.launchApp, message: "It crashed.")
        let (model, _) = await makeModel(session)
        await model.relaunch()
        #expect(model.status(of: .relaunch) == .failed("It crashed."))
    }

    // MARK: Keychain

    @Test func keychainReset() async {
        let (model, session) = await makeModel()
        await model.resetKeychain()
        #expect(session.calls.last == .resetKeychain)
        session.fail(.resetKeychain, message: "Busy.")
        await model.resetKeychain()
        #expect(model.status(of: .keychain) == .failed("Busy."))
    }

    // MARK: Unsupported

    @Test func missingKindsDisableTheirCards() async {
        let (model, session) = await makeModel(appActions: [.statusBar])
        #expect(model.unsupportedReason(for: .push) == "Tether can’t send push notifications to this simulator.")
        #expect(model.unsupportedReason(for: .permission) != nil)
        #expect(model.unsupportedReason(for: .keychain) != nil)
        #expect(model.unsupportedReason(for: .statusBar) == nil)
        #expect(model.unsupportedReason(for: .deepLink) == nil)
        #expect(model.unsupportedReason(for: .relaunch) == nil)
        #expect(!model.canSendPush)
        await model.sendPush()
        await model.changePermission(.grant)
        await model.resetKeychain()
        #expect(session.calls == [.readStatusBar])
    }

    @Test func aPlainSessionStillOpensLinksAndRelaunches() async throws {
        let phone = FakeSession(device: FakeBackend.sampleDevices()[2])
        phone.setApps([AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", isDeveloperApp: true)])
        let model = AppActionsModel(session: PlainSession(base: phone), store: store)
        await model.refresh()
        #expect(model.actionsSession == nil)
        #expect(model.kinds.isEmpty)
        #expect(model.unsupportedReason(for: .push) == "Push notifications can be sent to simulators only.")
        #expect(model.unsupportedReason(for: .statusBar) == "The status bar can be changed on simulators only.")
        #expect(model.unsupportedReason(for: .deepLink) == nil)
        #expect(model.unsupportedReason(for: .relaunch) == nil)

        model.linkText = "notes://home"
        await model.openLink()
        await model.relaunch()
        #expect(phone.events == [.openURL(URL(string: "notes://home")!), .launch("com.example.Notes")])
    }

    /// What the app's demo shows: a plain fake session that offers the actions, and the demo store.
    @Test func aFakeSessionThatOffersTheActionsEnablesEveryCard() async {
        base.setAppActions(.all)
        let model = AppActionsModel(session: base, store: InMemoryAppActionsStore.demo())
        await model.refresh()
        for action in AppActionsModel.Action.allCases {
            #expect(model.unsupportedReason(for: action) == nil)
        }
        #expect(model.targetApp?.name == "Notes Demo")
        #expect(model.canSendPush)
        #expect(model.canChangePermission)
        #expect(model.canResetKeychain)
        #expect(model.savedPayloads.allSatisfy { PushPayload.problem(in: Data($0.json.utf8)) == nil })
        #expect(model.savedLinks.map(\.url) == ["notes://product/{id}", "notes://settings"])

        await model.sendPush()
        await model.changePermission(.grant)
        #expect(base.events == [
            .push(Data(PushPayload.example.utf8), bundleID: "com.example.Notes"),
            .permission(.grant, .location, bundleID: "com.example.Notes"),
        ])
    }

    @Test func missingCapabilitiesDisableLinksAndRelaunch() async {
        let session = FakeAppActionsSession(base: base, capabilities: [.display])
        let (model, _) = await makeModel(session)
        #expect(model.unsupportedReason(for: .deepLink) == "Tether can’t open links on this simulator.")
        #expect(model.unsupportedReason(for: .relaunch) == "Tether can’t launch apps on this simulator.")
        #expect(model.apps.isEmpty)
        model.linkText = "notes://home"
        #expect(!model.canOpenLink)
    }

    // MARK: Store

    @Test func userDefaultsStoreRoundTrip() throws {
        let suite = "AppActionsModelTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let device: DeviceID = "DEVICE-1"
        let remembered = RememberedAppActions(
            targetBundleID: "com.example.Notes",
            launchOverrides: LaunchOverrides(language: "ja", locale: "ja_JP", timeZone: "Asia/Tokyo")
        )
        let first = UserDefaultsAppActionsStore(defaults: defaults)
        first.save(remembered, for: device)
        first.savePayloads([SavedPushPayload(name: "A", json: "{}")])
        first.saveLinks([SavedDeepLink(name: "L", url: "x://{y}")])

        let second = UserDefaultsAppActionsStore(defaults: defaults)
        #expect(second.actions(for: device) == remembered)
        #expect(second.actions(for: "OTHER") == nil)
        #expect(second.savedPayloads() == [SavedPushPayload(name: "A", json: "{}")])
        #expect(second.savedLinks() == [SavedDeepLink(name: "L", url: "x://{y}")])
    }
}

/// A session that does not adopt `AppActionsSession`, as a phone's or an emulator's does not. It
/// passes on only what opening links and relaunching need.
private final class PlainSession: DeviceSession {
    let base: FakeSession

    init(base: FakeSession) { self.base = base }

    var device: DeviceDescriptor { base.device }
    var capabilities: DeviceCapabilities { base.capabilities }
    var display: (any DeviceDisplay)? { base.display }

    func screenshot() async throws -> Screenshot { try await base.screenshot() }
    func installedApps() async throws -> [AppInfo] { try await base.installedApps() }
    func foregroundApp() async throws -> AppInfo? { try await base.foregroundApp() }
    func openURL(_ url: URL) async throws { try await base.openURL(url) }

    @discardableResult
    func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try await base.launchApp(bundleID: bundleID, options: options)
    }
}
