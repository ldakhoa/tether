import Foundation
import CoreGraphics
public import TetherCore
public import TetherWebInspector
internal import TetherCoreFFI

/// Picks the web view an agent named, as the web view tools do, for code outside the core that
/// takes the same `page` argument (`open_web_inspector` in the app). Errors are sentences for the
/// agent.
public enum WebPageQuery {
    /// The page `query` names in `listing` (an id, a page number, a bundle id, or text in the URL
    /// or title), or the only one when `query` is nil or empty.
    public static func page(_ query: String?, in listing: WebInspectorListing) throws -> WebInspectorPage {
        do {
            return try WebInspectorAdapter.pick(query, from: listing)
        } catch FfiWebError.NoWebViews {
            throw AgentWindowRefusal(
                "There are no inspectable web views. \(listing.emptyReason.map { "\($0)" } ?? "")"
                    .trimmingCharacters(in: .whitespaces))
        } catch FfiWebError.PageNeeded(let pages) {
            throw AgentWindowRefusal(
                "More than one web view matches; pass one as page: \(names(pages)).")
        } catch FfiWebError.PageNotFound(let query, let pages) {
            throw AgentWindowRefusal(
                "No inspectable web view matches \(query); list_webviews shows them: \(names(pages)).")
        }
    }

    private static func names(_ pages: [FfiWebPage]) -> String {
        pages.map { "\($0.id) (\($0.title.isEmpty ? $0.url : $0.title))" }.joined(separator: ", ")
    }
}

/// Where a web view is on the device's screen, as the web view tools find it, for code outside
/// the core that maps between the screen and a page (the Web Inspector's element picker in the
/// mirror).
public enum WebViewScreenFrame {
    /// The screen rectangle, in points, where the page's visual viewport is drawn: the web view
    /// element in the device's accessibility tree, or else worked out from labels the page and the
    /// tree share. Nil when neither works.
    public static func frame(in tree: UIElement, viewport: WebViewport, page: any WebPageSession) async -> CGRect? {
        if let frame = WebViewFrameFinder.frame(in: tree, viewport: viewport) { return frame }
        guard let result = try? await page.evaluate(WebViewFrameFinder.sampleScript), !result.wasThrown,
            let text = result.value?.stringValue,
            let samples = WebViewFrameFinder.samples(fromJSON: text)
        else { return nil }
        return WebViewFrameFinder.calibratedFrame(in: tree, samples: samples, viewport: viewport)
    }
}
