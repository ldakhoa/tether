import Testing
import TetherCore
import TetherInspector
import TetherInspectorTesting

@Suite struct AppPickerListTests {
    /// In the order `AppActionsModel` keeps them: developer apps first, each group by name.
    let apps = [
        AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", isDeveloperApp: true),
        AppInfo(bundleID: "com.example.Recipes", name: "Recipes", isDeveloperApp: true),
        AppInfo(bundleID: "com.example.cafe-finder", name: "Café Finder"),
        AppInfo(bundleID: "com.apple.mobilenotes", name: "Notes", isSystemApp: true),
        AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", isSystemApp: true),
        AppInfo(bundleID: "com.example.zurich-transit", name: "Zürich Transit"),
    ]

    func ids(_ list: AppPickerList) -> [[String]] { list.sections.map { $0.apps.map(\.bundleID) } }

    @Test func emptyQueryShowsEveryAppInTwoSections() {
        let list = AppPickerList(apps: apps, query: "")
        #expect(list.sections.map(\.title) == ["Developer Apps", "Other Apps"])
        #expect(list.apps == apps)
        #expect(AppPickerList(apps: apps, query: "   ") == list)
    }

    @Test func matchesNamesIgnoringCase() {
        let list = AppPickerList(apps: apps, query: "NOTES")
        #expect(ids(list) == [["com.example.Notes"], ["com.apple.mobilenotes"]])
    }

    @Test func matchesBundleIdentifiers() {
        let list = AppPickerList(apps: apps, query: "mobilesafari")
        #expect(ids(list) == [["com.apple.mobilesafari"]])
        #expect(list.sections.map(\.title) == ["Other Apps"], "the empty Developer Apps section is dropped")
    }

    @Test func everyWordMustMatchNameOrBundleIdentifier() {
        #expect(ids(AppPickerList(apps: apps, query: "notes example")) == [["com.example.Notes"]])
        #expect(ids(AppPickerList(apps: apps, query: "demo apple")) == [])
    }

    @Test func noMatchLeavesNoSections() {
        let list = AppPickerList(apps: apps, query: "nothing like this")
        #expect(list.isEmpty)
        #expect(list.sections.isEmpty)
        #expect(list.highlight(movingFrom: nil, by: 1) == nil)
        #expect(list.initialHighlight(selected: "com.example.Notes") == nil)
    }

    @Test func ignoresDiacriticsBothWays() {
        #expect(ids(AppPickerList(apps: apps, query: "cafe")) == [["com.example.cafe-finder"]])
        #expect(ids(AppPickerList(apps: apps, query: "zurich")) == [["com.example.zurich-transit"]])
        #expect(ids(AppPickerList(apps: apps, query: "Zür")) == [["com.example.zurich-transit"]])
        #expect(ids(AppPickerList(apps: apps, query: "CAFÉ")) == [["com.example.cafe-finder"]])
    }

    @Test func highlightMovesAcrossSectionsAndStopsAtTheEnds() {
        let list = AppPickerList(apps: apps, query: "")
        #expect(list.highlight(movingFrom: nil, by: 1) == "com.example.Notes")
        #expect(list.highlight(movingFrom: nil, by: -1) == "com.example.zurich-transit")
        #expect(list.highlight(movingFrom: "com.example.Recipes", by: 1) == "com.example.cafe-finder")
        #expect(list.highlight(movingFrom: "com.example.cafe-finder", by: -1) == "com.example.Recipes")
        #expect(list.highlight(movingFrom: "com.example.Notes", by: -1) == "com.example.Notes")
        #expect(list.highlight(movingFrom: "com.example.zurich-transit", by: 1) == "com.example.zurich-transit")
        #expect(list.highlight(movingFrom: "gone.app", by: 1) == "com.example.Notes")
    }

    @Test func startsOnTheChosenAppWhenItIsShown() {
        #expect(AppPickerList(apps: apps, query: "").initialHighlight(selected: "com.apple.mobilesafari") == "com.apple.mobilesafari")
        #expect(AppPickerList(apps: apps, query: "notes").initialHighlight(selected: "com.apple.mobilesafari") == "com.example.Notes")
        #expect(AppPickerList(apps: apps, query: "").initialHighlight(selected: nil) == "com.example.Notes")
    }
}

@MainActor
@Suite struct AppPickerIconTests {
    @Test func fetchesAnIconOnceWhenItsRowAppears() async throws {
        let base = makeFakeSession()
        let model = AppActionsModel(session: FakeAppActionsSession(base: base), store: InMemoryAppActionsStore())
        await model.refresh()
        let safari = try #require(model.apps.first { $0.bundleID == "com.apple.mobilesafari" })
        #expect(model.icons[safari.bundleID] == nil, "only developer apps and the target load up front")
        model.loadIconIfNeeded(for: safari)
        model.loadIconIfNeeded(for: safari)
        for _ in 0..<50 where model.icons[safari.bundleID] == nil {
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(model.icons[safari.bundleID] != nil)
    }
}
