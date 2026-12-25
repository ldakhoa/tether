import Foundation
import Testing
@testable import Tether

private func scratchDefaults() -> UserDefaults {
    let name = "SettingsNavigationTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

struct SettingsNavigationTests {
    @Test func listsEveryPaneWithoutASearch() {
        let navigation = SettingsNavigation()
        #expect(navigation.visiblePanes == SettingsPane.allCases)
        #expect(navigation.selection == .general)
        #expect(navigation.hasResults)
    }

    @Test func searchMatchesSettingTitles() {
        var navigation = SettingsNavigation()
        navigation.search("touches")
        #expect(navigation.visiblePanes == [.general])
        navigation.search("slim")
        #expect(navigation.visiblePanes == [.simulators])
    }

    @Test func searchMatchesDescriptions() {
        // "background services" is only in the Slim Simulators description.
        var navigation = SettingsNavigation()
        navigation.search("background services")
        #expect(navigation.visiblePanes == [.simulators])
        navigation.search("github")
        #expect(navigation.visiblePanes == [.general])
        navigation.search("bluetooth")
        #expect(navigation.visiblePanes.isEmpty)
    }

    @Test func searchMatchesPaneNamesAndIgnoresCaseAndAccents() {
        var navigation = SettingsNavigation()
        navigation.search("PAIRED")
        #expect(navigation.visiblePanes == [.remote])
        // The pane's name, and General's menu bar setting, which mentions remote control.
        navigation.search("remote")
        #expect(navigation.visiblePanes == [.general, .remote])
        navigation.search("mcp")
        #expect(navigation.visiblePanes == [.agents])
        navigation.search("jev")
        #expect(navigation.visiblePanes == [.agents])
        navigation.search("api key")
        #expect(navigation.visiblePanes == [.agents])
        navigation.search("ambiguous taps")
        #expect(navigation.visiblePanes == [.agents])
        navigation.search("Rosé")
        #expect(navigation.visiblePanes.isEmpty)
        navigation.search("didn’t start")
        #expect(navigation.visiblePanes == [.simulators])
    }

    @Test func everyWordMustMatchOneSetting() {
        var navigation = SettingsNavigation()
        // Both words are in General, but in different settings.
        navigation.search("frame touch")
        #expect(navigation.visiblePanes.isEmpty)
        navigation.search("device frame")
        #expect(navigation.visiblePanes == [.general])
    }

    @Test func searchMovesTheSelectionToAMatch() {
        var navigation = SettingsNavigation(selection: .capture)
        navigation.search("pair")
        #expect(navigation.visiblePanes == [.remote])
        #expect(navigation.selection == .remote)
        // Nothing matches: the open pane stays.
        navigation.search("zzz")
        #expect(!navigation.hasResults)
        #expect(navigation.selection == .remote)
        // Clearing restores the list and keeps the pane.
        navigation.search("")
        #expect(navigation.visiblePanes == SettingsPane.allCases)
        #expect(navigation.selection == .remote)
    }

    @Test func selectingAHiddenPaneDoesNothing() {
        var navigation = SettingsNavigation()
        navigation.search("recording")
        #expect(navigation.selection == .capture)
        navigation.select(.remote)
        #expect(navigation.selection == .capture)
        navigation.search("")
        navigation.select(.remote)
        #expect(navigation.selection == .remote)
    }

    @Test func movesBackAndForwardBetweenVisitedPanes() {
        var navigation = SettingsNavigation()
        #expect(!navigation.canGoBack)
        #expect(!navigation.canGoForward)

        navigation.select(.appearance)
        navigation.show(.agents)
        navigation.show(.agents)
        navigation.goBack()
        #expect(navigation.selection == .appearance)
        navigation.goBack()
        #expect(navigation.selection == .general)
        #expect(!navigation.canGoBack)

        navigation.goForward()
        #expect(navigation.selection == .appearance)
        navigation.goForward()
        #expect(navigation.selection == .agents)
        #expect(!navigation.canGoForward)

        navigation.goBack()
        navigation.select(.remote)
        #expect(!navigation.canGoForward)
        navigation.goBack()
        #expect(navigation.selection == .appearance)
    }

    @Test func historyClearsSearchOnlyWhenItHidesTheDestination() {
        var navigation = SettingsNavigation()
        navigation.select(.appearance)
        navigation.search("pair")
        #expect(navigation.selection == .remote)
        navigation.goBack()
        #expect(navigation.selection == .appearance)
        #expect(navigation.query.isEmpty)

        navigation.goForward()
        navigation.search("remote")
        navigation.select(.general)
        navigation.goBack()
        #expect(navigation.selection == .remote)
        #expect(navigation.query == "remote")
    }

    @Test func everyPaneHasSearchableSettings() {
        for pane in SettingsPane.allCases {
            #expect(!pane.items.isEmpty, "\(pane)")
            #expect(pane.matches(pane.title))
        }
    }

    @Test func identifiersIncludeTheOldTabNames() {
        #expect(SettingsPane(identifier: "general") == .general)
        #expect(SettingsPane(identifier: "appearance") == .appearance)
        #expect(SettingsPane(identifier: "capture") == .capture)
        #expect(SettingsPane(identifier: "mcp") == .agents)
        #expect(SettingsPane(identifier: "Remote") == .remote)
        #expect(SettingsPane(identifier: "simulators") == .simulators)
        #expect(SettingsPane(identifier: "nonsense") == nil)
    }

    @Test func remembersTheLastPaneInTheLiveApp() {
        let defaults = scratchDefaults()
        let memory = SettingsPaneMemory(store: defaults)
        #expect(memory.initialPane() == .general)
        memory.remember(.capture)
        #expect(SettingsPaneMemory(store: defaults).initialPane() == .capture)
        // The launch argument wins, and an old name still works.
        #expect(memory.initialPane(launchArgument: "mcp") == .agents)
        #expect(memory.initialPane(launchArgument: "nonsense") == .capture)
    }

    @Test func theDemoAndTestsRememberNothing() {
        let memory = SettingsPaneMemory()
        #expect(memory.store == nil)
        memory.remember(.remote)
        #expect(SettingsPaneMemory().initialPane() == .general)
    }
}

@MainActor
struct MenuBarSettingTests {
    @Test func offByDefaultAndRememberedInTheLiveApp() {
        let defaults = scratchDefaults()
        let setting = MenuBarSetting(store: defaults)
        #expect(!setting.isShown)
        setting.setShown(true)
        #expect(setting.isShown)
        #expect(MenuBarSetting(store: defaults).isShown)
        setting.setShown(false)
        #expect(!MenuBarSetting(store: defaults).isShown)
    }

    @Test func theDemoStartsFromItsArgumentAndRemembersNothing() {
        let setting = MenuBarSetting(store: nil, shown: true)
        #expect(setting.isShown)
        setting.setShown(false)
        #expect(!setting.isShown)
        #expect(!MenuBarSetting(store: nil).isShown)
    }

    @Test func aSavedChoiceWinsOverTheDefault() {
        let defaults = scratchDefaults()
        defaults.set(false, forKey: Preferences.showInMenuBar)
        #expect(!MenuBarSetting(store: defaults, shown: true).isShown)
    }

    @Test func tetherKeepsRunningWhenItsLastWindowCloses() {
        // In the menu bar with the item shown, in the Dock without it, as before the setting.
        #expect(!MenuBarSetting.terminatesAfterLastWindowClosed(menuBarShown: true))
        #expect(!MenuBarSetting.terminatesAfterLastWindowClosed(menuBarShown: false))
    }

    @Test func theTestHostHasNoMenuBarItem() {
        #expect(!AppModel(environment: .demo()).menuBar.isShown)
    }
}
