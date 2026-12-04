import Foundation
import Testing
@testable import Tether

/// Help ▸ Report a Bug…: the page comes from Info.plist, carries the versions, and without a page
/// there is no menu item. Nothing here opens a browser or Finder.
struct BugReportTests {
    static var info: [String: Any] {
        [
            "TetherNewIssueURL": "https://example.com/team/tether/issues/new",
            "CFBundleShortVersionString": "0.1.0",
            "CFBundleVersion": "7",
        ]
    }

    private func query(_ url: URL) -> [String: String] {
        let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        return Dictionary(uniqueKeysWithValues: items.map { ($0.name, $0.value ?? "") })
    }

    @Test func thePageIsTheInfoPlistOneWithBothVersions() throws {
        let url = try #require(BugReport.newIssueURL(info: Self.info, macOSVersion: "Version 26.2 (Build 25C1)"))
        #expect(url.absoluteString.hasPrefix("https://example.com/team/tether/issues/new?"))
        let body = try #require(query(url)["body"])
        #expect(body.contains("**Tether:** 0.1.0 (7)"))
        #expect(body.contains("**macOS:** Version 26.2 (Build 25C1)"))
        #expect(body.contains("Attach the file Tether showed in Finder"))
        #expect(body.contains("Tether sent nothing"))
    }

    @Test func theRunningMacsVersionIsUsedByDefault() throws {
        let url = try #require(BugReport.newIssueURL(info: Self.info))
        #expect(try #require(query(url)["body"]).contains(ProcessInfo.processInfo.operatingSystemVersionString))
    }

    @Test func missingVersionsSayUnknown() throws {
        let url = try #require(BugReport.newIssueURL(info: ["TetherNewIssueURL": "https://example.com/issues/new"], macOSVersion: "26"))
        #expect(try #require(query(url)["body"]).contains("**Tether:** unknown (unknown)"))
    }

    @Test func anEmptyMissingOrUnsafeSettingMeansNoItem() {
        #expect(BugReport.newIssueURL(info: [:]) == nil)
        #expect(BugReport.newIssueURL(info: ["TetherNewIssueURL": ""]) == nil)
        #expect(BugReport.newIssueURL(info: ["TetherNewIssueURL": "  \n"]) == nil)
        // Build settings that were never filled in stay as their placeholder text.
        #expect(BugReport.newIssueURL(info: ["TetherNewIssueURL": "$(TETHER_NEW_ISSUE_URL)"]) == nil)
        #expect(BugReport.newIssueURL(info: ["TetherNewIssueURL": "http://example.com/issues/new"]) == nil)
        #expect(BugReport.newIssueURL(info: ["TetherNewIssueURL": "file:///etc/passwd"]) == nil)
    }

    /// The build setting reaches this app's Info.plist, which the test host carries.
    @Test func theBuiltAppHasAPageNextToTheUpdateFeed() throws {
        let info = Bundle.main.infoDictionary ?? [:]
        let page = try #require(info["TetherNewIssueURL"] as? String)
        let feed = try #require(info["SUFeedURL"] as? String)
        #expect(!page.isEmpty)
        // Both come from the one repository.
        let repository = try #require(feed.components(separatedBy: "/releases/").first)
        #expect(page == repository + "/issues/new")
        #expect(BugReport.liveURL != nil)
    }
}
