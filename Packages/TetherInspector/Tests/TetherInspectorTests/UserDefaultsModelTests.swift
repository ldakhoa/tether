import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct UserDefaultsModelTests {
    static let notes = AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", isDeveloperApp: true)
    static let group = "group.com.example.Notes"

    let base = makeFakeSession()

    private func makeModel(
        appActions: AppActionKinds = .all,
        loaded: Bool = true
    ) async -> (UserDefaultsModel, FakeAppActionsSession) {
        let session = FakeAppActionsSession(base: base, appActions: appActions)
        session.setUserDefaults(
            [
                DefaultsDomainContents(
                    domain: DefaultsDomain(name: Self.notes.bundleID, kind: .app),
                    entries: [
                        DefaultsEntry(key: "theme", value: .string("dark")),
                        DefaultsEntry(key: "launches", value: .integer(12)),
                        DefaultsEntry(key: "tour", value: .bool(false)),
                        DefaultsEntry(key: "tags", value: .array([.string("a"), .string("b")])),
                    ]),
                DefaultsDomainContents(
                    domain: DefaultsDomain(name: Self.group, kind: .appGroup),
                    entries: [DefaultsEntry(key: "token", value: .string("abc"))]),
            ], for: Self.notes.bundleID)
        let model = UserDefaultsModel(app: Self.notes, session: session)
        if loaded { await model.refresh() }
        return (model, session)
    }

    // MARK: Loading

    @Test func loadingShowsTheAppsOwnDomainFirstWithItsEntriesSortedByKey() async {
        let (model, session) = await makeModel()
        #expect(model.domains.map(\.domain.name) == [Self.notes.bundleID, Self.group])
        #expect(model.selectedDomain?.domain.kind == .app)
        #expect(model.visibleEntries.map(\.key) == ["launches", "tags", "theme", "tour"])
        #expect(model.hasLoaded && !model.isLoading)
        #expect(session.calls == [.readUserDefaults(bundleID: Self.notes.bundleID, domain: nil)])
    }

    @Test func anotherDomainCanBeChosenAndAMissingOneFallsBackToTheApp() async {
        let (model, _) = await makeModel()
        model.selectedDomainName = Self.group
        #expect(model.visibleEntries.map(\.key) == ["token"])
        model.selectedDomainName = "gone"
        #expect(model.selectedDomain?.domain.name == Self.notes.bundleID)
        #expect(model.title(of: DefaultsDomain(name: "x", kind: .app)) == "App")
        #expect(model.title(of: DefaultsDomain(name: "group.x", kind: .appGroup)) == "group.x")
    }

    @Test func theFilterMatchesKeysValuesAndTypes() async {
        let (model, _) = await makeModel()
        model.searchText = "THEM"
        #expect(model.visibleEntries.map(\.key) == ["theme"])
        model.searchText = "dark"
        #expect(model.visibleEntries.map(\.key) == ["theme"])
        model.searchText = "bool"
        #expect(model.visibleEntries.map(\.key) == ["tour"])
        model.searchText = "2 items"
        #expect(model.visibleEntries.map(\.key) == ["tags"])
        model.searchText = "  "
        #expect(model.visibleEntries.count == 4)
        model.searchText = "zzz"
        #expect(model.visibleEntries.isEmpty)
    }

    @Test func aFailedLoadShowsTheMessageAndKeepsWhatWasThere() async {
        let (model, session) = await makeModel()
        session.fail(.readUserDefaults, message: "The app is not installed.")
        await model.refresh()
        #expect(model.errorMessage == "The app is not installed.")
        #expect(model.domains.count == 2)
    }

    @Test func aDomainThatDisappearedIsNoLongerSelected() async {
        let (model, session) = await makeModel()
        model.selectedDomainName = Self.group
        session.setUserDefaults([session.domainsForTest(of: Self.notes.bundleID)[0]], for: Self.notes.bundleID)
        await model.refresh()
        #expect(model.selectedDomainName == nil)
        #expect(model.selectedDomain?.domain.name == Self.notes.bundleID)
    }

    // MARK: Editing

    @Test func editingStartsFromTheEntrysTypeAndText() async throws {
        let (model, _) = await makeModel()
        let entry = try #require(model.visibleEntries.first { $0.key == "tags" })
        model.beginEditing(entry)
        let draft = try #require(model.draft)
        #expect(!draft.isNew)
        #expect(draft.key == "tags" && draft.kind == .array && draft.domain == Self.notes.bundleID)
        #expect(draft.text == entry.value.editableText)
        #expect(model.draftProblem == nil)
        #expect(model.canSaveDraft)
    }

    @Test func aNewKeyNeedsAnUnusedNameAndAValueOfItsType() async throws {
        let (model, _) = await makeModel()
        model.beginAdding()
        #expect(model.draft?.isNew == true && model.draft?.kind == .string)
        #expect(model.draftProblem == "Give the key a name.")
        #expect(!model.canSaveDraft)

        model.draft?.key = "theme"
        #expect(model.draftProblem?.contains("already exists") == true)

        model.draft?.key = "volume"
        model.changeDraftKind(to: .integer)
        model.draft?.text = "loud"
        #expect(model.draftProblem == "\"loud\" is not a whole number.")
        model.draft?.text = "11"
        #expect(model.draftProblem == nil)
        #expect(model.canSaveDraft)
    }

    @Test func changingTheKindKeepsTextThatStillReadsAndOtherwiseStartsOver() async throws {
        let (model, _) = await makeModel()
        model.beginAdding()
        model.draft?.text = "42"
        model.changeDraftKind(to: .integer)
        #expect(model.draft?.text == "42")
        model.changeDraftKind(to: .real)
        #expect(model.draft?.text == "42")
        model.changeDraftKind(to: .bool)
        #expect(model.draft?.text == "true")
        model.changeDraftKind(to: .array)
        #expect(model.draft?.text == "[]")
        model.changeDraftKind(to: .dictionary)
        #expect(model.draft?.text == "{}")
        model.changeDraftKind(to: .date)
        let dateText = model.draft?.text ?? ""
        let parsed = DefaultsValue.parse(dateText, as: .date)
        #expect(parsed.isSuccess)
        model.changeDraftKind(to: .string)
        #expect(model.draft?.kind == .string)
    }

    @Test func savingWritesTheTypedValueReloadsAndClosesTheEditor() async throws {
        let (model, session) = await makeModel()
        model.beginAdding()
        model.draft?.key = "volume"
        model.changeDraftKind(to: .integer)
        model.draft?.text = "11"
        #expect(await model.saveDraft())
        #expect(model.draft == nil)
        #expect(model.hasChanged && !model.isRelaunched)
        #expect(session.calls.contains(.setUserDefault(.integer(11), key: "volume", domain: Self.notes.bundleID, bundleID: Self.notes.bundleID)))
        #expect(model.visibleEntries.contains { $0.key == "volume" && $0.value == .integer(11) })
        #expect(session.savedDefaults(of: Self.notes.bundleID, in: Self.notes.bundleID)["volume"] == .integer(11))
    }

    @Test func editingAnExistingValueReplacesItAndAGroupKeyGoesToTheGroup() async throws {
        let (model, session) = await makeModel()
        model.selectedDomainName = Self.group
        model.beginEditing(try #require(model.visibleEntries.first))
        model.changeDraftKind(to: .integer)
        model.draft?.text = "5"
        #expect(await model.saveDraft())
        #expect(session.savedDefaults(of: Self.notes.bundleID, in: Self.group)["token"] == .integer(5))
        #expect(session.savedDefaults(of: Self.notes.bundleID, in: Self.notes.bundleID)["token"] == nil)
    }

    @Test func aFailedSaveKeepsTheEditorOpenAndSaysWhy() async throws {
        let (model, session) = await makeModel()
        session.fail(.setUserDefault, message: "The simulator refused.")
        model.beginAdding()
        model.draft?.key = "k"
        model.draft?.text = "v"
        #expect(await model.saveDraft() == false)
        #expect(model.draft != nil)
        #expect(model.errorMessage == "The simulator refused.")
        #expect(!model.hasChanged)
        #expect(!model.isSaving)
    }

    @Test func anInvalidDraftIsNotSent() async throws {
        let (model, session) = await makeModel()
        model.beginAdding()
        model.draft?.key = "k"
        model.changeDraftKind(to: .dictionary)
        model.draft?.text = "[1]"
        #expect(await model.saveDraft() == false)
        #expect(session.calls.allSatisfy { if case .setUserDefault = $0 { false } else { true } })
    }

    @Test func deletingRemovesTheKeyAndReloads() async throws {
        let (model, session) = await makeModel()
        let entry = try #require(model.visibleEntries.first { $0.key == "tour" })
        await model.remove(entry)
        #expect(session.calls.contains(.removeUserDefault(key: "tour", domain: Self.notes.bundleID, bundleID: Self.notes.bundleID)))
        #expect(!model.visibleEntries.contains { $0.key == "tour" })
        #expect(model.hasChanged)
    }

    @Test func aFailedDeleteSaysWhyAndChangesNothing() async throws {
        let (model, session) = await makeModel()
        session.fail(.removeUserDefault, message: "Busy.")
        await model.remove(try #require(model.visibleEntries.first))
        #expect(model.errorMessage == "Busy.")
        #expect(!model.hasChanged)
        #expect(model.visibleEntries.count == 4)
    }

    // MARK: Relaunch

    @Test func relaunchQuitsARunningCopyAndTheChangeCueIsClearedByIt() async throws {
        let (model, session) = await makeModel()
        await model.remove(try #require(model.visibleEntries.first))
        #expect(model.hasChanged && !model.isRelaunched)
        await model.relaunch()
        #expect(model.isRelaunched && !model.isRelaunching)
        let launch = try #require(session.calls.compactMap { call -> AppLaunchOptions? in
            if case .launchApp(Self.notes.bundleID, let options) = call { options } else { nil }
        }.last)
        #expect(launch.terminateRunning)
        // A later change asks for another relaunch.
        await model.remove(try #require(model.visibleEntries.first))
        #expect(!model.isRelaunched)
    }

    @Test func aFailedRelaunchSaysWhy() async {
        let (model, session) = await makeModel()
        session.fail(.launchApp, message: "No such app.")
        await model.relaunch()
        #expect(model.errorMessage == "No such app.")
        #expect(!model.isRelaunched)
    }

    // MARK: Which apps get the item

    @Test func theItemIsOfferedForNonSystemAppsOnADeviceThatCanDoIt() async {
        base.setApps([
            Self.notes,
            AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", isSystemApp: true),
        ])
        let capable = AppsModel(session: FakeAppActionsSession(base: base))
        #expect(capable.canEditUserDefaults(Self.notes))
        #expect(capable.userDefaultsModel(for: Self.notes)?.app == Self.notes)
        #expect(!capable.canEditUserDefaults(AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", isSystemApp: true)))
        #expect(capable.userDefaultsModel(for: AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", isSystemApp: true)) == nil)

        let without = AppsModel(session: FakeAppActionsSession(base: base, appActions: [.pushNotifications]))
        #expect(!without.canEditUserDefaults(Self.notes))
        // A session that is not an AppActionsSession at all, like a physical device's.
        let plain = AppsModel(session: base)
        #expect(!plain.canEditUserDefaults(Self.notes))
    }
}

private extension Result {
    var isSuccess: Bool { if case .success = self { true } else { false } }
}

private extension FakeAppActionsSession {
    func domainsForTest(of bundleID: String) -> [DefaultsDomainContents] {
        let own = DefaultsDomainContents(
            domain: DefaultsDomain(name: bundleID, kind: .app),
            entries: savedDefaults(of: bundleID, in: bundleID).map { DefaultsEntry(key: $0.key, value: $0.value) })
        return [own]
    }
}
