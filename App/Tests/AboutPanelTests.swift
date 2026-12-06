import AppKit
import Foundation
import Testing
@testable import Tether

/// Tether ▸ About Tether: the line under the version names the license and links to the
/// repository from Info.plist. Nothing here opens a window or a browser.
@MainActor
struct AboutPanelTests {
    @Test func theLinkGoesToTheRepository() throws {
        let url = try #require(AboutPanel.repositoryURL(info: ["TetherRepositoryURL": "https://example.com/team/tether"]))
        let credits = AboutPanel.credits(repository: url)
        #expect(credits.string == AboutPanel.licenseLine + "\n" + AboutPanel.linkTitle)
        let linkStart = (credits.string as NSString).range(of: AboutPanel.linkTitle).location
        #expect(credits.attribute(.link, at: linkStart, effectiveRange: nil) as? URL == url)
        // The license line itself is not a link.
        #expect(credits.attribute(.link, at: 0, effectiveRange: nil) == nil)
    }

    @Test func aBuildWithoutARepositoryShowsTheLicenseAlone() {
        #expect(AboutPanel.repositoryURL(info: [:]) == nil)
        #expect(AboutPanel.repositoryURL(info: ["TetherRepositoryURL": " \n"]) == nil)
        // A setting that was never substituted, and addresses that are not web pages.
        #expect(AboutPanel.repositoryURL(info: ["TetherRepositoryURL": "$(TETHER_REPOSITORY_URL)"]) == nil)
        #expect(AboutPanel.repositoryURL(info: ["TetherRepositoryURL": "http://example.com/tether"]) == nil)
        #expect(AboutPanel.repositoryURL(info: ["TetherRepositoryURL": "file:///etc/passwd"]) == nil)
        #expect(AboutPanel.credits(repository: nil).string == AboutPanel.licenseLine)
    }

    /// The build setting reaches this app's Info.plist, which the test host carries.
    @Test func theBuiltAppLinksToTheRepositoryItUpdatesFrom() throws {
        let info = Bundle.main.infoDictionary ?? [:]
        let repository = try #require(AboutPanel.repositoryURL(info: info))
        let feed = try #require(info["SUFeedURL"] as? String)
        #expect(feed.hasPrefix(repository.absoluteString + "/releases/"))
        #expect(AboutPanel.options(info: info)[.credits] is NSAttributedString)
    }
}
